//! 版本化、带哈希链的 canonical Session Event 日志。

use crate::{SessionError, Transcript, atomic_write_bytes};
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// 当前写入的 schema 版本。2 引入 `transcript_delta`，3 引入 `transcript_patch`；
/// 版本 1、2 的日志仍可读取。旧程序会明确拒绝含更高版本事件的日志。
pub const SESSION_EVENT_SCHEMA_VERSION: u32 = 3;
/// 允许读取的最低 schema 版本。
const MIN_SUPPORTED_SCHEMA_VERSION: u32 = 1;
/// `transcript_delta` 事件引入的 schema 版本。
const DELTA_SCHEMA_VERSION: u32 = 2;
/// `transcript_patch` 事件引入的 schema 版本。
const PATCH_SCHEMA_VERSION: u32 = 3;
pub(crate) const TRANSCRIPT_SAVED_KIND: &str = "transcript_saved";
pub(crate) const TRANSCRIPT_DELTA_KIND: &str = "transcript_delta";
pub(crate) const TRANSCRIPT_PATCH_KIND: &str = "transcript_patch";
/// 内存里最多缓存多少个日志文件的重放状态。
const REPLAY_CACHE_MAX_LOGS: usize = 16;
const TRANSCRIPT_SUPERSEDED_KIND: &str = "transcript_snapshot_superseded";
/// 状态事件（快照 + 增量）数量超过该值时，保存后压缩一次日志。
pub const COMPACTION_MAX_STATE_EVENTS: usize = 200;
/// 日志字节数超过该值且存在可合并的状态事件时压缩。
pub const COMPACTION_MAX_LOG_BYTES: u64 = 16 * 1024 * 1024;
/// 会话收尾（关闭）时，状态事件数超过该较小阈值才合并为一份完整快照。
pub const FINALIZE_MIN_STATE_EVENTS: usize = 20;

#[derive(Debug, Serialize, Deserialize)]
struct TranscriptDeltaPayload {
    /// 本增量所基于的状态事件（快照或上一个增量）的 sequence。
    base_sequence: u64,
    /// 新增条目在 transcript 中的起始下标（等于增量前的条目数）。
    start: usize,
    entries: Vec<crate::TranscriptEntry>,
}

/// 对已有条目的修改：把条目文本里的若干区间替换掉。
#[derive(Debug, Serialize, Deserialize)]
struct EntryEdit {
    index: usize,
    hunks: Vec<crate::transcript_patch::Hunk>,
}

/// 「修改若干已有条目 + 追加新条目」的补丁。写盘量与变化量成正比。
#[derive(Debug, Serialize, Deserialize)]
struct TranscriptPatchPayload {
    /// 本补丁所基于的状态事件的 sequence。
    base_sequence: u64,
    /// 补丁前的条目数；校验用，同时是 `appended` 的起始下标。
    base_len: usize,
    #[serde(default)]
    edits: Vec<EntryEdit>,
    #[serde(default)]
    appended: Vec<crate::TranscriptEntry>,
}

#[derive(Clone)]
struct Replayed {
    transcript: Transcript,
    /// 最近一个状态事件的 sequence。
    state_sequence: u64,
    /// 状态事件（快照+增量）总数。
    state_events: usize,
}

/// 一个日志文件追加后的已知状态。文件长度与修改时间都没变，就说明期间没有别人写过，
/// 追加时可以直接复用，而不必重新读取、校验、重放整个日志。
#[derive(Clone)]
struct CachedLog {
    len: u64,
    modified: Option<SystemTime>,
    last_sequence: u64,
    last_checksum: String,
    state: Option<Replayed>,
    state_event: Option<CanonicalSessionEvent>,
}

fn replay_cache() -> std::sync::MutexGuard<'static, HashMap<PathBuf, CachedLog>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedLog>>> = OnceLock::new();
    CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalSessionEvent {
    pub schema_version: u32,
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub kind: String,
    pub payload: Value,
    pub previous_checksum: String,
    pub checksum: String,
}

#[derive(Serialize)]
struct ChecksumMaterial<'a> {
    schema_version: u32,
    sequence: u64,
    timestamp_ms: u64,
    kind: &'a str,
    payload: &'a Value,
    previous_checksum: &'a str,
}

#[derive(Debug, Clone)]
pub struct SessionEventLog {
    path: PathBuf,
}

/// 显式修复崩溃时未写完的最后一条 canonical event 后的结果。
///
/// 修复仅会删除文件末尾没有换行、且被 JSON 解析器判定为 EOF 截断的字节。
/// 已经完整写入的事件、日志中间的损坏以及哈希链错误都不会被自动忽略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionEventTailRecovery {
    /// 从文件尾部删除的字节数。
    pub truncated_bytes: u64,
    /// 修复后保留并完成校验的事件数。
    pub retained_events: usize,
}

impl SessionEventLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn effective_path(&self) -> Result<PathBuf, SessionError> {
        poem_config::cache_migration::redirected_directory(&self.path)
            .map_err(|reason| SessionError::InvalidInput { reason })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(
        &self,
        kind: impl Into<String>,
        payload: Value,
    ) -> Result<CanonicalSessionEvent, SessionError> {
        let _guard = append_lock()
            .lock()
            .map_err(|_| SessionError::InvalidInput {
                reason: "session event append lock poisoned".to_string(),
            })?;
        let _file_lock = crate::private_storage::lock_path(&self.effective_path()?)
            .map_err(|e| SessionError::io("lock canonical session events", e))?;
        let path = self.effective_path()?;
        let base = self.state_for(&path)?;
        let kind: String = kind.into();
        // 会改变 transcript 状态的事件不能靠「旧状态 + 新序号」缓存：它们的合法性要由
        // 重放来判定（例如不连续的增量必须被拒绝）。这类事件写完后丢弃缓存，
        // 下一次读取重新完整校验。
        let affects_state = matches!(
            kind.as_str(),
            TRANSCRIPT_SAVED_KIND | TRANSCRIPT_DELTA_KIND | TRANSCRIPT_PATCH_KIND
        );
        let (event, written) =
            self.push_event_after(base.last_sequence, &base.last_checksum, kind, payload)?;
        if affects_state {
            replay_cache().remove(&path);
        } else {
            store_cache(
                &path,
                fs::metadata(&path)
                    .map(|m| m.len())
                    .unwrap_or(base.len + written),
                event.sequence,
                event.checksum.clone(),
                base.state,
                base.state_event,
            );
        }
        Ok(event)
    }

    /// 在已持有锁的前提下追加一行事件（只追加，不改写已有内容）。
    /// 调用方给出上一条事件的 sequence 与校验和，因此不必读取整个日志。
    /// 返回事件与实际写入的字节数（含换行），用来精确推算写入后的文件长度。
    fn push_event_after(
        &self,
        last_sequence: u64,
        last_checksum: &str,
        kind: String,
        payload: Value,
    ) -> Result<(CanonicalSessionEvent, u64), SessionError> {
        let sequence = last_sequence + 1;
        let previous_checksum = last_checksum.to_string();
        let timestamp_ms = now_ms();
        let checksum = checksum_for(
            SESSION_EVENT_SCHEMA_VERSION,
            sequence,
            timestamp_ms,
            &kind,
            &payload,
            &previous_checksum,
        )?;
        let event = CanonicalSessionEvent {
            schema_version: SESSION_EVENT_SCHEMA_VERSION,
            sequence,
            timestamp_ms,
            kind,
            payload,
            previous_checksum,
            checksum,
        };
        // 只迁移「按规则会被加密」的文件。其他文件名永远没有加密前缀，若不加此判断，
        // 每次追加都会被误判为未迁移的明文而整文件重写（破坏只追加语义）。
        // `cfg!(test)` 对 tests/ 下的集成测试不成立，所以不能只靠它。
        if !crate::root_registry::is_test_process()
            && crate::private_storage::protected(&self.effective_path()?)
        {
            use std::io::Read;
            let path = self.effective_path()?;
            if let Ok(mut file) = fs::File::open(&path) {
                let mut prefix = [0u8; 14];
                let count = file
                    .read(&mut prefix)
                    .map_err(|e| SessionError::io("read session envelope", e))?;
                if count > 0 && !prefix[..count].starts_with(b"POEM-SEALED-1:") {
                    let events = self.load_verified()?;
                    rewrite_events(&path, &events)?;
                }
            }
        }
        let value = serde_json::to_value(&event).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "error-serialize-canonical-session-event",
                &[("error", &error.to_string())],
            ),
        })?;
        let line = serde_json::to_vec(&value).map_err(|error| SessionError::InvalidInput {
            reason: error.to_string(),
        })?;
        let sealed = crate::private_storage::seal(&self.effective_path()?, &line)
            .map_err(|error| SessionError::io("encrypt session event", error))?;
        let line_len = sealed.len() as u64 + 1;
        crate::atomic_write::append_jsonl_content(&self.path, &sealed, true)?;
        Ok((event, line_len))
    }

    /// 保存 transcript。
    ///
    /// 内容与已落盘状态相同则不写入；是已落盘状态的严格追加扩展（前缀逐条完全相同）
    /// 则只追加一行 `transcript_delta`；已有条目只改了几处（外加可能的追加）且补丁明显
    /// 更小则追加一行 `transcript_patch`；其余情况追加完整快照。均不改写已有事件。
    /// 状态事件数或日志字节数超过阈值时，保存后压缩一次。
    ///
    /// 日志文件自上次追加后没变时直接复用内存里的重放状态，不再重新读取整个日志。
    pub fn append_transcript(
        &self,
        transcript: &Transcript,
    ) -> Result<CanonicalSessionEvent, SessionError> {
        let _guard = append_lock()
            .lock()
            .map_err(|_| SessionError::InvalidInput {
                reason: "session event append lock poisoned".to_string(),
            })?;
        let _file_lock = crate::private_storage::lock_path(&self.effective_path()?)
            .map_err(|e| SessionError::io("lock canonical session events", e))?;
        let path = self.effective_path()?;
        let CachedLog {
            len: base_len,
            state: current,
            state_event,
            last_sequence,
            last_checksum,
            ..
        } = self.state_for(&path)?;

        if current
            .as_ref()
            .is_some_and(|state| state.transcript == *transcript)
        {
            let event = state_event
                .clone()
                .ok_or_else(|| SessionError::InvalidInput {
                    reason: "replayed state event is missing".to_string(),
                })?;
            store_cache(
                &path,
                base_len,
                last_sequence,
                last_checksum,
                current,
                state_event,
            );
            return Ok(event);
        }

        let (kind, payload) = match &current {
            Some(state)
                if transcript.entries.len() > state.transcript.entries.len()
                    && transcript.entries[..state.transcript.entries.len()]
                        == state.transcript.entries[..] =>
            {
                let start = state.transcript.entries.len();
                let payload = serde_json::to_value(TranscriptDeltaPayload {
                    base_sequence: state.state_sequence,
                    start,
                    entries: transcript.entries[start..].to_vec(),
                })
                .map_err(|error| SessionError::InvalidInput {
                    reason: error.to_string(),
                })?;
                (TRANSCRIPT_DELTA_KIND, payload)
            }
            Some(state) => match build_patch(&state.transcript, transcript, state.state_sequence) {
                Some(patch) => (
                    TRANSCRIPT_PATCH_KIND,
                    serde_json::to_value(patch).map_err(|error| SessionError::InvalidInput {
                        reason: error.to_string(),
                    })?,
                ),
                None => (
                    TRANSCRIPT_SAVED_KIND,
                    serde_json::json!({ "transcript": transcript }),
                ),
            },
            None => (
                TRANSCRIPT_SAVED_KIND,
                serde_json::json!({ "transcript": transcript }),
            ),
        };
        let (event, written) =
            self.push_event_after(last_sequence, &last_checksum, kind.to_string(), payload)?;
        let new_len = fs::metadata(&path)
            .map(|m| m.len())
            .unwrap_or(base_len + written);

        let state_events = current.as_ref().map_or(0, |state| state.state_events) + 1;
        // 字节阈值随当前内容大小放宽：一份快照本身就超过阈值的巨型会话，
        // 不能因此每保存两次就整体重写一次。
        let transcript_bytes: u64 = transcript
            .entries
            .iter()
            .map(|entry| (entry.kind.len() + entry.text.len()) as u64)
            .sum();
        let byte_limit = COMPACTION_MAX_LOG_BYTES.max(transcript_bytes.saturating_mul(4));
        let too_big = state_events > COMPACTION_MAX_STATE_EVENTS
            || (state_events > 1 && new_len > byte_limit);
        if too_big {
            // 压缩会整体改写文件，缓存随之作废；下次追加重新加载。
            replay_cache().remove(&path);
            let events = self.load_verified()?;
            self.compact_locked(&events)?;
        } else {
            store_cache(
                &path,
                new_len,
                event.sequence,
                event.checksum.clone(),
                Some(Replayed {
                    transcript: transcript.clone(),
                    state_sequence: event.sequence,
                    state_events,
                }),
                Some(event.clone()),
            );
        }
        Ok(event)
    }

    /// 显式压缩：把「快照 + 增量」合并成新的完整快照并原子重写日志。
    /// 保留所有事件的 sequence/timestamp（工作流事件引用仍有效）；压缩前后
    /// `latest_transcript` 完全相同。
    pub fn compact(&self) -> Result<bool, SessionError> {
        let _guard = append_lock()
            .lock()
            .map_err(|_| SessionError::InvalidInput {
                reason: "session event append lock poisoned".to_string(),
            })?;
        let _file_lock = crate::private_storage::lock_path(&self.effective_path()?)
            .map_err(|e| SessionError::io("lock canonical session events", e))?;
        let events = self.load_verified()?;
        self.compact_locked(&events)
    }

    /// 会话收尾入口：状态事件数超过 `FINALIZE_MIN_STATE_EVENTS` 时压缩一次。
    /// 不在保存热路径调用；返回值表示是否实际压缩。
    pub fn finalize(&self) -> Result<bool, SessionError> {
        let _guard = append_lock()
            .lock()
            .map_err(|_| SessionError::InvalidInput {
                reason: "session event append lock poisoned".to_string(),
            })?;
        let _file_lock = crate::private_storage::lock_path(&self.effective_path()?)
            .map_err(|e| SessionError::io("lock canonical session events", e))?;
        let events = self.load_verified()?;
        let Some(state) = replay_transcript(&events)? else {
            return Ok(false);
        };
        if state.state_events <= FINALIZE_MIN_STATE_EVENTS {
            return Ok(false);
        }
        self.compact_locked(&events)
    }

    fn compact_locked(&self, events: &[CanonicalSessionEvent]) -> Result<bool, SessionError> {
        let Some(state) = replay_transcript(events)? else {
            return Ok(false);
        };
        if state.state_events <= 1 {
            return Ok(false);
        }
        let mut compacted = events.to_vec();
        for event in &mut compacted {
            let is_state = event.kind == TRANSCRIPT_SAVED_KIND
                || event.kind == TRANSCRIPT_DELTA_KIND
                || event.kind == TRANSCRIPT_PATCH_KIND;
            if !is_state {
                continue;
            }
            if event.sequence == state.state_sequence {
                event.kind = TRANSCRIPT_SAVED_KIND.to_string();
                event.payload = serde_json::json!({ "transcript": state.transcript });
                event.schema_version = SESSION_EVENT_SCHEMA_VERSION;
            } else {
                event.kind = TRANSCRIPT_SUPERSEDED_KIND.to_string();
                event.payload = serde_json::json!({ "superseded": true });
            }
        }
        rebuild_hash_chain(&mut compacted)?;
        let path = self.effective_path()?;
        replay_cache().remove(&path);
        rewrite_events(&path, &compacted)?;
        Ok(true)
    }

    /// Encrypt a verified legacy log under the same lock as append/compaction.
    pub fn encrypt_legacy_records(&self) -> Result<(), SessionError> {
        if crate::root_registry::is_test_process() {
            return Ok(());
        }
        let _guard = append_lock()
            .lock()
            .map_err(|_| SessionError::InvalidInput {
                reason: "session event lock poisoned".into(),
            })?;
        let path = self.effective_path()?;
        let _file_lock = crate::private_storage::lock_path(&path)
            .map_err(|e| SessionError::io("lock legacy session", e))?;
        use std::io::Read;
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(SessionError::io("read legacy session", e)),
        };
        let mut prefix = [0u8; 14];
        let count = file
            .read(&mut prefix)
            .map_err(|e| SessionError::io("read legacy session", e))?;
        if count == 0 || prefix[..count].starts_with(b"POEM-SEALED-1:") {
            return Ok(());
        }
        let modified = file.metadata().and_then(|m| m.modified()).ok();
        drop(file);
        let events = self.load_verified()?;
        rewrite_events(&path, &events)?;
        if let Some(modified) = modified {
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .and_then(|f| f.set_modified(modified))
                .map_err(|e| SessionError::io("preserve migrated session time", e))?;
        }
        replay_cache().remove(&path);
        Ok(())
    }

    pub fn export_plaintext(&self) -> Result<Vec<u8>, SessionError> {
        let mut bytes = Vec::new();
        for event in self.load_verified()? {
            serde_json::to_writer(&mut bytes, &event).map_err(|e| SessionError::InvalidInput {
                reason: e.to_string(),
            })?;
            bytes.push(b'\n');
        }
        Ok(bytes)
    }

    pub(crate) fn import_plaintext(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
        let text = std::str::from_utf8(bytes).map_err(|e| SessionError::InvalidInput {
            reason: e.to_string(),
        })?;
        let events = parse_verified_events(text)?;
        let _lock = crate::private_storage::lock_path(path)
            .map_err(|e| SessionError::io("lock imported session", e))?;
        rewrite_events(path, &events)
    }

    pub fn load_verified(&self) -> Result<Vec<CanonicalSessionEvent>, SessionError> {
        let file = match fs::File::open(self.effective_path()?) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(SessionError::io(
                    t_with_params("session.readCanonicalSessionEventLogFailed", &[]),
                    error,
                ));
            }
        };
        let path = self.effective_path()?;
        let events = parse_verified_event_reader(BufReader::new(file), &path)?;
        Ok(events)
    }

    /// 显式修复一次由进程崩溃造成的未完成尾写。
    ///
    /// 普通读取始终保持 fail-closed，不会调用本方法或修改磁盘。本方法也只接受非常
    /// 窄的可恢复形态：至少一条已有事件通过完整校验，最后一段没有换行，并且该段是
    /// EOF 截断的 JSON（或截断的 UTF-8 字符）。完整但校验失败的事件仍返回错误。
    pub fn recover_incomplete_tail(
        &self,
    ) -> Result<Option<SessionEventTailRecovery>, SessionError> {
        let _guard = append_lock()
            .lock()
            .map_err(|_| SessionError::InvalidInput {
                reason: "session event append lock poisoned".to_string(),
            })?;
        let _file_lock = crate::private_storage::lock_path(&self.effective_path()?)
            .map_err(|e| SessionError::io("lock canonical session events", e))?;
        let bytes = match fs::read(self.effective_path()?) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(SessionError::io(
                    t_with_params("session.readCanonicalSessionEventLogFailed", &[]),
                    error,
                ));
            }
        };
        if bytes.starts_with(b"POEM-SEALED-1:") {
            self.load_verified()?;
            return Ok(None);
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        if bytes.ends_with(b"\n") {
            let content =
                std::str::from_utf8(&bytes).map_err(|error| SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.sessionEventLineJsonCorrupted",
                        &[("line", "unknown"), ("error", &error.to_string())],
                    ),
                })?;
            parse_verified_events(content)?;
            return Ok(None);
        }

        let Some(last_newline) = bytes.iter().rposition(|byte| *byte == b'\n') else {
            // 尾部之前没有已校验的事件时，直接截断等于把任意损坏当作空日志接受。
            let content =
                std::str::from_utf8(&bytes).map_err(|error| SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.sessionEventLineJsonCorrupted",
                        &[("line", "1"), ("error", &error.to_string())],
                    ),
                })?;
            parse_verified_events(content)?;
            return Ok(None);
        };
        let prefix_end = last_newline + 1;
        let prefix = std::str::from_utf8(&bytes[..prefix_end]).map_err(|error| {
            SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionEventLineJsonCorrupted",
                    &[("line", "unknown"), ("error", &error.to_string())],
                ),
            }
        })?;
        let retained_events = parse_verified_events(prefix)?;
        if retained_events.is_empty() {
            return Err(SessionError::InvalidInput {
                reason:
                    "refusing to recover a canonical session event log without a verified event"
                        .to_string(),
            });
        }

        let tail = &bytes[prefix_end..];
        if tail.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        let recoverable = match std::str::from_utf8(tail) {
            Ok(tail) => match serde_json::from_str::<CanonicalSessionEvent>(tail) {
                Ok(_) => false,
                Err(error) if error.is_eof() => true,
                Err(error) => {
                    return Err(SessionError::InvalidInput {
                        reason: t_with_params(
                            "session.sessionEventLineJsonCorrupted",
                            &[
                                ("line", &(retained_events.len() + 1).to_string()),
                                ("error", &error.to_string()),
                            ],
                        ),
                    });
                }
            },
            Err(error) if error.error_len().is_none() => true,
            Err(error) => {
                return Err(SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.sessionEventLineJsonCorrupted",
                        &[
                            ("line", &(retained_events.len() + 1).to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
        };
        if !recoverable {
            let content =
                std::str::from_utf8(&bytes).map_err(|error| SessionError::InvalidInput {
                    reason: error.to_string(),
                })?;
            parse_verified_events(content)?;
            return Ok(None);
        }

        replay_cache().remove(&self.effective_path()?);
        let truncated_bytes = (bytes.len() - prefix_end) as u64;
        let file = fs::OpenOptions::new()
            .write(true)
            .open(self.effective_path()?)
            .map_err(|error| {
                SessionError::io("打开 canonical session event log 进行尾部恢复失败", error)
            })?;
        file.set_len(prefix_end as u64).map_err(|error| {
            SessionError::io("截断 canonical session event log 的未完成尾部失败", error)
        })?;
        file.sync_all().map_err(|error| {
            SessionError::io("同步已恢复的 canonical session event log 失败", error)
        })?;
        Ok(Some(SessionEventTailRecovery {
            truncated_bytes,
            retained_events: retained_events.len(),
        }))
    }

    pub fn latest_transcript(&self) -> Result<Option<Transcript>, SessionError> {
        let path = self.effective_path()?;
        Ok(self.state_for(&path)?.state.map(|state| state.transcript))
    }

    /// 已校验的日志状态。缓存有效（文件长度与修改时间都没变）直接复用；否则整体读取、
    /// 校验、重放，并回填缓存。任何外部改动都会让缓存失效并重新完整校验，仍然 fail-closed。
    fn state_for(&self, path: &Path) -> Result<CachedLog, SessionError> {
        if let Some(cached) = peek_valid_cache(path) {
            return Ok(cached);
        }
        // 先取元数据再读文件：读取期间文件若又被追加，缓存里记录的长度会落后于真实长度，
        // 下一次校验自然失效，不会把过期状态当成最新。
        let meta = fs::metadata(path).ok();
        let events = self.load_verified()?;
        let state = replay_transcript(&events)?;
        let state_event = state.as_ref().and_then(|state| {
            events
                .iter()
                .find(|event| event.sequence == state.state_sequence)
                .cloned()
        });
        let (last_sequence, last_checksum) = events.last().map_or((0, String::new()), |event| {
            (event.sequence, event.checksum.clone())
        });
        let cached = CachedLog {
            len: meta.as_ref().map_or(0, |meta| meta.len()),
            modified: meta.as_ref().and_then(|meta| meta.modified().ok()),
            last_sequence,
            last_checksum,
            state,
            state_event,
        };
        if meta.is_some() {
            insert_cache(path, cached.clone());
        }
        Ok(cached)
    }
}

fn delta_error(reason: impl Into<String>) -> SessionError {
    SessionError::InvalidInput {
        reason: format!("canonical transcript_delta rejected: {}", reason.into()),
    }
}

fn patch_error(reason: impl Into<String>) -> SessionError {
    SessionError::InvalidInput {
        reason: format!("canonical transcript_patch rejected: {}", reason.into()),
    }
}

/// 计算把 `old` 变成 `new` 的补丁。不适用（条目被删除、条目类型变化、补丁并不明显更小、
/// 或补丁自检不通过）时返回 `None`，调用方改写完整快照。
fn build_patch(
    old: &Transcript,
    new: &Transcript,
    base_sequence: u64,
) -> Option<TranscriptPatchPayload> {
    use crate::transcript_patch::{apply, diff, encoded_size};
    if new.entries.len() < old.entries.len() {
        return None;
    }
    let mut edits = Vec::new();
    let mut patch_bytes = 0usize;
    let mut changed_bytes = 0usize;
    for (index, (before, after)) in old.entries.iter().zip(&new.entries).enumerate() {
        if before == after {
            continue;
        }
        if before.kind != after.kind {
            return None;
        }
        let hunks = diff(&before.text, &after.text);
        // 自检：补丁必须能精确还原新文本，否则不信任 diff。
        if apply(&before.text, &hunks).ok().as_deref() != Some(after.text.as_str()) {
            return None;
        }
        patch_bytes += encoded_size(&hunks);
        changed_bytes += after.text.len();
        edits.push(EntryEdit { index, hunks });
    }
    let appended = new.entries[old.entries.len()..].to_vec();
    for entry in &appended {
        let size = entry.kind.len() + entry.text.len() + 32;
        patch_bytes += size;
        changed_bytes += size;
    }
    if edits.is_empty() && appended.is_empty() {
        return None;
    }
    // 只有明显更小才值得：否则完整快照更简单，也更利于之后的压缩。
    if patch_bytes.saturating_mul(2) > changed_bytes {
        return None;
    }
    Some(TranscriptPatchPayload {
        base_sequence,
        base_len: old.entries.len(),
        edits,
        appended,
    })
}

fn apply_patch(
    transcript: &mut Transcript,
    patch: &TranscriptPatchPayload,
    state_sequence: u64,
) -> Result<(), SessionError> {
    if patch.base_sequence != state_sequence {
        return Err(patch_error("base_sequence does not match previous state"));
    }
    if patch.base_len != transcript.entries.len() {
        return Err(patch_error(
            "base_len does not match the current entry count",
        ));
    }
    if patch.edits.is_empty() && patch.appended.is_empty() {
        return Err(patch_error("empty patch"));
    }
    let mut previous_index: Option<usize> = None;
    for edit in &patch.edits {
        if edit.index >= patch.base_len || previous_index.is_some_and(|prev| edit.index <= prev) {
            return Err(patch_error("edit index out of range or not increasing"));
        }
        previous_index = Some(edit.index);
        let entry = &mut transcript.entries[edit.index];
        entry.text = crate::transcript_patch::apply(&entry.text, &edit.hunks)
            .map_err(|reason| patch_error(reason))?;
    }
    transcript.entries.extend(patch.appended.iter().cloned());
    Ok(())
}

/// 返回仍然有效的缓存副本：文件长度与修改时间都与记录一致才可用。
fn peek_valid_cache(path: &Path) -> Option<CachedLog> {
    let cached = replay_cache().get(path).cloned()?;
    let meta = fs::metadata(path).ok()?;
    if meta.len() == cached.len && meta.modified().ok() == cached.modified {
        Some(cached)
    } else {
        replay_cache().remove(path);
        None
    }
}

fn insert_cache(path: &Path, cached: CachedLog) {
    let mut cache = replay_cache();
    if cache.len() >= REPLAY_CACHE_MAX_LOGS && !cache.contains_key(path) {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), cached);
}

/// 记录刚写完的日志状态。`expected_len` 是按写入字节数推算的文件长度：
/// 实际长度与之不符，说明期间有别的进程也写过这个文件（例如 CLI 与 GUI 同时写同一会话），
/// 此时宁可不缓存，让下一次操作重新读取完整日志，也不能带着过期的序号继续追加。
fn store_cache(
    path: &Path,
    expected_len: u64,
    last_sequence: u64,
    last_checksum: String,
    state: Option<Replayed>,
    state_event: Option<CanonicalSessionEvent>,
) {
    let meta = fs::metadata(path).ok();
    let Some(meta) = meta.filter(|meta| meta.len() == expected_len) else {
        replay_cache().remove(path);
        return;
    };
    insert_cache(
        path,
        CachedLog {
            len: meta.len(),
            modified: meta.modified().ok(),
            last_sequence,
            last_checksum,
            state,
            state_event,
        },
    );
}

/// 从最近的完整快照起按序重放增量。增量不连续（base_sequence/起始下标不匹配）
/// 或出现在任何快照之前，均按损坏处理并报错。
fn replay_transcript(events: &[CanonicalSessionEvent]) -> Result<Option<Replayed>, SessionError> {
    let mut state: Option<Replayed> = None;
    for event in events {
        match event.kind.as_str() {
            TRANSCRIPT_SAVED_KIND => {
                let value = event.payload.get("transcript").cloned().ok_or_else(|| {
                    SessionError::InvalidInput {
                        reason: t_with_params("session.transcriptSavedEventMissingTranscript", &[]),
                    }
                })?;
                let transcript =
                    serde_json::from_value(value).map_err(|e| SessionError::InvalidInput {
                        reason: e.to_string(),
                    })?;
                // 每个未被压缩的状态事件（快照或增量）都计数；快照不能把计数清零，
                // 否则全是快照的日志永远不会触发压缩阈值。
                let state_events = state.as_ref().map_or(0, |prev| prev.state_events) + 1;
                state = Some(Replayed {
                    transcript,
                    state_sequence: event.sequence,
                    state_events,
                });
            }
            TRANSCRIPT_DELTA_KIND => {
                if event.schema_version < DELTA_SCHEMA_VERSION {
                    return Err(delta_error("delta event with legacy schema version"));
                }
                let delta: TranscriptDeltaPayload = serde_json::from_value(event.payload.clone())
                    .map_err(|e| delta_error(e.to_string()))?;
                let current = state
                    .as_mut()
                    .ok_or_else(|| delta_error("delta without a base snapshot"))?;
                if delta.base_sequence != current.state_sequence {
                    return Err(delta_error("base_sequence does not match previous state"));
                }
                if delta.start != current.transcript.entries.len() || delta.entries.is_empty() {
                    return Err(delta_error("start index is not contiguous"));
                }
                current.transcript.entries.extend(delta.entries);
                current.state_sequence = event.sequence;
                current.state_events += 1;
            }
            TRANSCRIPT_PATCH_KIND => {
                if event.schema_version < PATCH_SCHEMA_VERSION {
                    return Err(patch_error("patch event with legacy schema version"));
                }
                let patch: TranscriptPatchPayload = serde_json::from_value(event.payload.clone())
                    .map_err(|e| patch_error(e.to_string()))?;
                let current = state
                    .as_mut()
                    .ok_or_else(|| patch_error("patch without a base snapshot"))?;
                apply_patch(&mut current.transcript, &patch, current.state_sequence)?;
                current.state_sequence = event.sequence;
                current.state_events += 1;
            }
            _ => {}
        }
    }
    Ok(state)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn parse_verified_event_reader(
    reader: impl BufRead,
    path: &Path,
) -> Result<Vec<CanonicalSessionEvent>, SessionError> {
    let mut events = Vec::new();
    let mut previous_checksum = String::new();

    for (index, line) in reader.lines().enumerate() {
        let line = line.map_err(|error| {
            SessionError::io(
                t_with_params("session.readCanonicalSessionEventLogFailed", &[]),
                error,
            )
        })?;
        if line.trim().is_empty() {
            continue;
        }
        let plain = crate::private_storage::open(path, line.as_bytes())
            .map_err(|e| SessionError::io("decrypt session event", e))?;
        let event: CanonicalSessionEvent =
            serde_json::from_slice(&plain).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionEventLineJsonCorrupted",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        verify_event(&event, events.len(), index, &previous_checksum)?;
        previous_checksum = event.checksum.clone();
        events.push(event);
    }
    Ok(events)
}

fn verify_event(
    event: &CanonicalSessionEvent,
    event_count: usize,
    line_index: usize,
    previous_checksum: &str,
) -> Result<(), SessionError> {
    let expected_sequence = event_count as u64 + 1;
    if !(MIN_SUPPORTED_SCHEMA_VERSION..=SESSION_EVENT_SCHEMA_VERSION)
        .contains(&event.schema_version)
        || event.sequence != expected_sequence
        || event.previous_checksum != previous_checksum
    {
        return Err(SessionError::InvalidInput {
            reason: t_with_params(
                "session.sessionEventLineChainMismatch",
                &[("line", &(line_index + 1).to_string())],
            ),
        });
    }
    let expected = checksum_for(
        event.schema_version,
        event.sequence,
        event.timestamp_ms,
        &event.kind,
        &event.payload,
        &event.previous_checksum,
    )?;
    if event.checksum != expected {
        return Err(SessionError::InvalidInput {
            reason: t_with_params(
                "session.sessionEventLineChecksumMismatch",
                &[("line", &(line_index + 1).to_string())],
            ),
        });
    }
    Ok(())
}

fn rebuild_hash_chain(events: &mut [CanonicalSessionEvent]) -> Result<(), SessionError> {
    let mut previous_checksum = String::new();
    for event in events {
        event.previous_checksum = previous_checksum;
        event.checksum = checksum_for(
            event.schema_version,
            event.sequence,
            event.timestamp_ms,
            &event.kind,
            &event.payload,
            &event.previous_checksum,
        )?;
        previous_checksum = event.checksum.clone();
    }
    Ok(())
}

fn rewrite_events(path: &Path, events: &[CanonicalSessionEvent]) -> Result<(), SessionError> {
    let mut content = Vec::new();
    for event in events {
        let line = serde_json::to_vec(event).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "error-serialize-canonical-session-event",
                &[("error", &error.to_string())],
            ),
        })?;
        let sealed = crate::private_storage::seal(path, &line)
            .map_err(|e| SessionError::io("encrypt session event", e))?;
        content.extend(sealed);
        content.push(b'\n');
    }
    atomic_write_bytes(path, &content)
}

fn parse_verified_events(content: &str) -> Result<Vec<CanonicalSessionEvent>, SessionError> {
    let mut events = Vec::new();
    let mut previous_checksum = String::new();
    for (index, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: CanonicalSessionEvent =
            serde_json::from_str(line).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionEventLineJsonCorrupted",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        let expected_sequence = events.len() as u64 + 1;
        if !(MIN_SUPPORTED_SCHEMA_VERSION..=SESSION_EVENT_SCHEMA_VERSION)
            .contains(&event.schema_version)
            || event.sequence != expected_sequence
            || event.previous_checksum != previous_checksum
        {
            return Err(SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionEventLineChainMismatch",
                    &[("line", &(index + 1).to_string())],
                ),
            });
        }
        let expected = checksum_for(
            event.schema_version,
            event.sequence,
            event.timestamp_ms,
            &event.kind,
            &event.payload,
            &event.previous_checksum,
        )?;
        if event.checksum != expected {
            return Err(SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionEventLineChecksumMismatch",
                    &[("line", &(index + 1).to_string())],
                ),
            });
        }
        previous_checksum = event.checksum.clone();
        events.push(event);
    }
    Ok(events)
}

fn append_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn checksum_for(
    schema_version: u32,
    sequence: u64,
    timestamp_ms: u64,
    kind: &str,
    payload: &Value,
    previous_checksum: &str,
) -> Result<String, SessionError> {
    let bytes = serde_json::to_vec(&ChecksumMaterial {
        schema_version,
        sequence,
        timestamp_ms,
        kind,
        payload,
        previous_checksum,
    })
    .map_err(|error| SessionError::InvalidInput {
        reason: t_with_params(
            "session.serializeSessionEventChecksumMaterialFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_builds_sequence_and_hash_chain() {
        let root = tempfile::tempdir().unwrap();
        let log = SessionEventLog::new(root.path().join("events.jsonl"));
        let first = log.append("one", serde_json::json!({"value": 1})).unwrap();
        let second = log.append("two", serde_json::json!({"value": 2})).unwrap();
        assert_eq!(first.sequence, 1);
        assert_eq!(second.sequence, 2);
        assert_eq!(second.previous_checksum, first.checksum);
        assert_eq!(log.load_verified().unwrap().len(), 2);
    }

    #[test]
    fn shorter_transcript_retains_the_previous_full_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let log = SessionEventLog::new(root.path().join("events.jsonl"));
        let entry = crate::TranscriptEntry {
            kind: "message".into(),
            text: "saved".into(),
        };
        let full = Transcript {
            entries: vec![entry.clone(), entry.clone()],
        };
        log.append_transcript(&full).unwrap();
        let shortened = Transcript {
            entries: vec![entry],
        };
        log.append_transcript(&shortened).unwrap();
        let events = log.load_verified().unwrap();
        // 新设计不再改写旧快照：被缩短前的完整快照原样保留在日志中。
        let checkpoint = events
            .iter()
            .find(|event| event.kind == "transcript_saved")
            .unwrap();
        assert_eq!(
            checkpoint.payload["transcript"]["entries"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(log.latest_transcript().unwrap().unwrap(), shortened);
    }

    #[test]
    fn tampering_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        log.append("one", serde_json::json!({"value": 1})).unwrap();
        let content = fs::read_to_string(&path)
            .unwrap()
            .replace("\"value\":1", "\"value\":9");
        fs::write(&path, content).unwrap();
        assert!(log.load_verified().is_err());
    }

    #[test]
    fn explicit_recovery_truncates_only_an_incomplete_tail_and_can_continue() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        let first = log.append("one", serde_json::json!({"value": 1})).unwrap();
        let original_len = fs::metadata(&path).unwrap().len();
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"schema_version\":1,\"sequence\":2")
            .unwrap();

        assert!(log.load_verified().is_err());
        let recovery = log.recover_incomplete_tail().unwrap().unwrap();

        assert_eq!(recovery.retained_events, 1);
        assert!(recovery.truncated_bytes > 0);
        assert_eq!(fs::metadata(&path).unwrap().len(), original_len);
        let second = log.append("two", serde_json::json!({"value": 2})).unwrap();
        assert_eq!(second.sequence, 2);
        assert_eq!(second.previous_checksum, first.checksum);
        assert_eq!(log.load_verified().unwrap().len(), 2);
    }

    #[test]
    fn recovery_preserves_a_valid_event_without_final_newline() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        log.append("one", serde_json::json!({"value": 1})).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.pop(), Some(b'\n'));
        fs::write(&path, &bytes).unwrap();

        assert_eq!(log.recover_incomplete_tail().unwrap(), None);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(log.load_verified().unwrap().len(), 1);
    }

    #[test]
    fn recovery_rejects_complete_but_tampered_tail() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        log.append("one", serde_json::json!({"value": 1})).unwrap();
        log.append("two", serde_json::json!({"value": 2})).unwrap();
        let content = fs::read_to_string(&path)
            .unwrap()
            .replace("\"value\":2", "\"value\":9");
        fs::write(&path, content.trim_end()).unwrap();
        let before = fs::read(&path).unwrap();

        assert!(log.recover_incomplete_tail().is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn recovery_does_not_turn_an_incomplete_first_event_into_an_empty_log() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        fs::write(&path, b"{\"schema_version\":1").unwrap();
        let before = fs::read(&path).unwrap();

        assert!(log.recover_incomplete_tail().is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    fn growing_transcript(len: usize) -> Transcript {
        Transcript {
            entries: (0..len)
                .map(|i| crate::TranscriptEntry {
                    kind: "message".into(),
                    text: format!("entry-{i}"),
                })
                .collect(),
        }
    }

    #[test]
    fn snapshot_only_logs_count_state_events_and_get_compacted() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        // 每次都改写同一条目 => 永远不是严格追加 => 每次都是完整快照。
        for i in 0..(COMPACTION_MAX_STATE_EVENTS + 5) {
            let transcript = Transcript {
                entries: vec![crate::TranscriptEntry {
                    kind: "message_record".to_string(),
                    text: format!("rewritten-{i}"),
                }],
            };
            log.append_transcript(&transcript).unwrap();
        }
        let events = log.load_verified().unwrap();
        let live = events
            .iter()
            .filter(|e| e.kind == TRANSCRIPT_SAVED_KIND)
            .count();
        assert!(
            live <= 10,
            "snapshot-only log must be compacted, found {live} live snapshots"
        );
        let latest = log.latest_transcript().unwrap().unwrap();
        assert_eq!(
            latest.entries[0].text,
            format!("rewritten-{}", COMPACTION_MAX_STATE_EVENTS + 4)
        );
    }

    #[test]
    fn finalize_merges_state_events_into_one_snapshot_and_keeps_transcript() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        for len in 1..=(FINALIZE_MIN_STATE_EVENTS + 5) {
            log.append_transcript(&growing_transcript(len)).unwrap();
        }
        let before_latest = log.latest_transcript().unwrap().unwrap();
        let before_len = fs::metadata(&path).unwrap().len();

        assert!(log.finalize().unwrap());

        assert_eq!(log.latest_transcript().unwrap().unwrap(), before_latest);
        let events = log.load_verified().unwrap();
        let full_snapshots = events
            .iter()
            .filter(|event| event.kind == TRANSCRIPT_SAVED_KIND)
            .count();
        let deltas = events
            .iter()
            .filter(|event| event.kind == TRANSCRIPT_DELTA_KIND)
            .count();
        assert_eq!(full_snapshots, 1);
        assert_eq!(deltas, 0);
        assert!(fs::metadata(&path).unwrap().len() < before_len);

        // 收尾后再追加仍正确：纯追加走增量，哈希链继续延长。
        let next = growing_transcript(FINALIZE_MIN_STATE_EVENTS + 6);
        let appended = log.append_transcript(&next).unwrap();
        assert_eq!(appended.kind, TRANSCRIPT_DELTA_KIND);
        assert_eq!(log.latest_transcript().unwrap().unwrap(), next);
        assert_eq!(log.load_verified().unwrap().len(), events.len() + 1);
    }

    #[test]
    fn external_modification_invalidates_the_read_cache() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        log.append_transcript(&growing_transcript(3)).unwrap();
        // 先读一次，使缓存生效。
        assert_eq!(
            log.latest_transcript().unwrap().unwrap(),
            growing_transcript(3)
        );
        // 外部把文件改坏：缓存不能掩盖损坏，必须重新完整校验并报错。
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes.len() / 2;
        bytes[at] ^= 0x01;
        fs::write(&path, bytes).unwrap();
        assert!(log.latest_transcript().is_err());
    }

    #[test]
    fn generic_append_keeps_the_hash_chain_without_rereading_the_log() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        log.append_transcript(&growing_transcript(2)).unwrap();
        for i in 0..20 {
            log.append("model_usage", serde_json::json!({"i": i}))
                .unwrap();
            log.append_transcript(&growing_transcript(3 + i)).unwrap();
        }
        let events = log.load_verified().unwrap();
        assert_eq!(events.len(), 1 + 40);
        assert_eq!(
            log.latest_transcript().unwrap().unwrap(),
            growing_transcript(22)
        );
    }

    #[test]
    fn a_foreign_writer_between_appends_is_detected_not_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        log.append_transcript(&growing_transcript(2)).unwrap();
        // 另一个进程在缓存之后追加了一行（这里直接往文件尾部写一条合法事件）。
        let foreign = SessionEventLog::new(root.path().join("copy.jsonl"));
        fs::copy(&path, foreign.path()).unwrap();
        foreign
            .append("foreign", serde_json::json!({"x": 1}))
            .unwrap();
        fs::copy(foreign.path(), &path).unwrap();
        // 缓存里的长度已对不上，追加必须基于磁盘上的真实尾部。
        log.append("mine", serde_json::json!({"y": 2})).unwrap();
        let events = log.load_verified().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[2].sequence, 3);
    }

    #[test]
    fn huge_snapshots_do_not_force_a_rewrite_every_other_save() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        // 单条内容大于字节阈值的 1/4 之外，也不应触发反复压缩：用小阈值之外的逻辑断言即可，
        // 这里验证状态事件很少时日志不会被反复整体重写。
        let big = "x".repeat(300_000);
        let mut transcript = Transcript {
            entries: vec![crate::TranscriptEntry {
                kind: "message".into(),
                text: big.clone(),
            }],
        };
        log.append_transcript(&transcript).unwrap();
        let mut rewrites = 0;
        let mut last_len = fs::metadata(&path).unwrap().len();
        for i in 0..30 {
            transcript.entries.push(crate::TranscriptEntry {
                kind: "message".into(),
                text: format!("m{i}"),
            });
            log.append_transcript(&transcript).unwrap();
            let len = fs::metadata(&path).unwrap().len();
            if len < last_len {
                rewrites += 1;
            }
            last_len = len;
        }
        assert_eq!(rewrites, 0);
    }

    #[test]
    fn state_affecting_generic_append_is_validated_on_next_read() {
        let root = tempfile::tempdir().unwrap();
        let log = SessionEventLog::new(root.path().join("events.jsonl"));
        log.append_transcript(&growing_transcript(1)).unwrap();
        assert!(log.latest_transcript().is_ok());
        // 不连续的增量经通用 append 写入：必须在下一次读取时被拒绝，而不是被缓存掩盖。
        log.append(
            "transcript_delta",
            serde_json::json!({"base_sequence": 1, "start": 9, "entries": [{"kind":"m","text":"x"}]}),
        )
        .unwrap();
        assert!(log.latest_transcript().is_err());
    }

    #[test]
    fn finalize_is_a_no_op_below_threshold() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        for len in 1..=3 {
            log.append_transcript(&growing_transcript(len)).unwrap();
        }
        let before = fs::read(&path).unwrap();
        assert!(!log.finalize().unwrap());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
