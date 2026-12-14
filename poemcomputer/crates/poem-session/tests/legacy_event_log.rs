//! 事件日志增量（transcript_delta）与旧格式兼容测试。
//! `fixtures/legacy_events_v1.jsonl` 由改动前的代码生成（schema_version 1，含多次保存、
//! 编辑、缩短的快照），不可重新生成。

use poem_session::{
    COMPACTION_MAX_STATE_EVENTS, SESSION_EVENT_SCHEMA_VERSION, SessionEventLog, Transcript,
    TranscriptEntry,
};
use std::fs;
use std::path::PathBuf;

fn entry(text: impl Into<String>) -> TranscriptEntry {
    TranscriptEntry {
        kind: "message".into(),
        text: text.into(),
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn copy_legacy(dir: &tempfile::TempDir) -> PathBuf {
    let path = dir.path().join("events.jsonl");
    fs::copy(fixture("legacy_events_v1.jsonl"), &path).unwrap();
    path
}

fn expected_legacy() -> Transcript {
    serde_json::from_slice(&fs::read(fixture("legacy_events_v1.expected.json")).unwrap()).unwrap()
}

#[test]
fn legacy_v1_log_loads_with_valid_chain() {
    let log = SessionEventLog::new(fixture("legacy_events_v1.jsonl"));
    let events = log.load_verified().unwrap();
    assert_eq!(events.len(), 9);
    assert!(events.iter().all(|event| event.schema_version == 1));
    assert_eq!(log.latest_transcript().unwrap().unwrap(), expected_legacy());
}

#[test]
fn legacy_log_accepts_new_appends_and_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_legacy(&dir);
    let log = SessionEventLog::new(&path);
    let mut transcript = expected_legacy();
    transcript.entries.push(entry("after-upgrade"));
    let before = fs::read(&path).unwrap();
    let event = log.append_transcript(&transcript).unwrap();
    assert_eq!(event.kind, "transcript_delta");
    let after = fs::read(&path).unwrap();
    assert_eq!(&after[..before.len()], &before[..]);
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    assert!(log.compact().unwrap());
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    assert!(
        log.load_verified()
            .unwrap()
            .iter()
            .any(|e| e.schema_version == 1)
            || log.load_verified().unwrap().len() == 10
    );
}

#[test]
fn many_saves_mixing_appends_and_edits_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript::default();
    let mut snapshots = 0;
    let mut deltas = 0;
    for i in 0..120 {
        if i % 7 == 6 {
            let mid = transcript.entries.len() / 2;
            transcript.entries[mid].text.push_str("-edited");
        } else {
            transcript.entries.push(entry(format!("message {i}")));
        }
        let event = log.append_transcript(&transcript).unwrap();
        match event.kind.as_str() {
            "transcript_delta" => deltas += 1,
            "transcript_saved" => snapshots += 1,
            other => panic!("unexpected kind {other}"),
        }
        assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    }
    assert!(deltas > 50 && snapshots > 10, "{deltas} {snapshots}");
    // load_verified 校验整条哈希链。
    log.load_verified().unwrap();
}

#[test]
fn repeated_identical_save_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let transcript = Transcript {
        entries: vec![entry("a")],
    };
    let first = log.append_transcript(&transcript).unwrap();
    let bytes = fs::read(&path).unwrap();
    let second = log.append_transcript(&transcript).unwrap();
    assert_eq!(first, second);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let mut grown = transcript.clone();
    grown.entries.push(entry("b"));
    log.append_transcript(&grown).unwrap();
    let bytes = fs::read(&path).unwrap();
    log.append_transcript(&grown).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn write_volume_is_proportional_to_new_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript {
        entries: (0..1000)
            .map(|i| {
                entry(format!(
                    "message number {i} with some body text to add weight"
                ))
            })
            .collect(),
    };
    log.append_transcript(&transcript).unwrap();
    let before = fs::read(&path).unwrap();
    transcript.entries.push(entry("one more"));
    let event = log.append_transcript(&transcript).unwrap();
    assert_eq!(event.kind, "transcript_delta");
    let after = fs::read(&path).unwrap();
    let growth = after.len() - before.len();
    assert!(
        (growth as f64) < after.len() as f64 * 0.05,
        "growth {growth} of {}",
        after.len()
    );
    // 没有整文件重写：旧字节原样保留为前缀。
    assert_eq!(&after[..before.len()], &before[..]);
}

#[test]
fn compaction_threshold_preserves_transcript_and_allows_more_appends() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript::default();
    let mut compacted_len = None;
    let mut last_size = 0u64;
    for i in 0..(COMPACTION_MAX_STATE_EVENTS + 5) {
        transcript.entries.push(entry(format!("m{i}")));
        log.append_transcript(&transcript).unwrap();
        assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
        let size = fs::metadata(&path).unwrap().len();
        if size < last_size && compacted_len.is_none() {
            compacted_len = Some(i);
        }
        last_size = size;
    }
    assert!(compacted_len.is_some(), "compaction never triggered");
    transcript.entries.push(entry("post"));
    log.append_transcript(&transcript).unwrap();
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    let before = log.latest_transcript().unwrap();
    log.compact().unwrap();
    assert_eq!(log.latest_transcript().unwrap(), before);
    log.load_verified().unwrap();
}

fn tamper_delta(path: &PathBuf, from: &str, to: &str) {
    let content = fs::read_to_string(path).unwrap();
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let last = lines.last_mut().unwrap();
    assert!(last.contains("transcript_delta"));
    *last = last.replacen(from, to, 1);
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

#[test]
fn discontinuous_delta_is_rejected() {
    for (from, to) in [
        ("\"start\":1", "\"start\":0"),
        ("\"base_sequence\":1", "\"base_sequence\":7"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let log = SessionEventLog::new(&path);
        let mut transcript = Transcript {
            entries: vec![entry("a")],
        };
        log.append_transcript(&transcript).unwrap();
        transcript.entries.push(entry("b"));
        log.append_transcript(&transcript).unwrap();
        // 仅改 payload 会触发校验和失败；这里同样要求被拒绝（fail-closed）。
        tamper_delta(&path, from, to);
        assert!(log.latest_transcript().is_err());
    }
}

#[test]
fn discontinuous_delta_with_valid_checksum_is_rejected() {
    // 构造校验和合法、但下标不连续的增量：用 append 写入自定义 kind 事件。
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    log.append_transcript(&Transcript {
        entries: vec![entry("a")],
    })
    .unwrap();
    log.append(
        "transcript_delta",
        serde_json::json!({"base_sequence": 1, "start": 5, "entries": [{"kind":"message","text":"x"}]}),
    )
    .unwrap();
    assert!(log.latest_transcript().is_err());
    let dir2 = tempfile::tempdir().unwrap();
    let log2 = SessionEventLog::new(dir2.path().join("events.jsonl"));
    log2.append(
        "transcript_delta",
        serde_json::json!({"base_sequence": 0, "start": 0, "entries": [{"kind":"message","text":"x"}]}),
    )
    .unwrap();
    assert!(log2.latest_transcript().is_err());
}

#[test]
fn delta_crash_tail_is_recoverable_and_fails_closed_until_then() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript {
        entries: vec![entry("a")],
    };
    log.append_transcript(&transcript).unwrap();
    let good_len = fs::metadata(&path).unwrap().len();
    transcript.entries.push(entry("b"));
    log.append_transcript(&transcript).unwrap();
    // 模拟崩溃：增量行只写了一半。
    let bytes = fs::read(&path).unwrap();
    let cut = good_len as usize + (bytes.len() - good_len as usize) / 2;
    fs::write(&path, &bytes[..cut]).unwrap();
    assert!(log.latest_transcript().is_err());
    let recovery = log.recover_incomplete_tail().unwrap().unwrap();
    assert_eq!(recovery.retained_events, 1);
    assert_eq!(fs::metadata(&path).unwrap().len(), good_len);
    assert_eq!(
        log.latest_transcript().unwrap().unwrap().entries,
        vec![entry("a")]
    );
    log.append_transcript(&transcript).unwrap();
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
}

#[test]
fn schema_version_is_bumped_and_old_readers_would_reject_it() {
    // 旧程序只接受较低的 schema 版本，遇到更高版本会明确拒绝。
    assert_eq!(SESSION_EVENT_SCHEMA_VERSION, 3);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    log.append_transcript(&Transcript {
        entries: vec![entry("a")],
    })
    .unwrap();
    for event in log.load_verified().unwrap() {
        assert_ne!(event.schema_version, 1);
    }
    // 新程序拒绝未来版本。
    let content = fs::read_to_string(&path)
        .unwrap()
        .replace("\"schema_version\":3", "\"schema_version\":4");
    fs::write(&path, content).unwrap();
    assert!(log.load_verified().is_err());
}

fn big_message(tools: usize) -> String {
    let mut text = String::from("{\"status\":\"streaming\",\"tools\":[");
    for i in 0..tools {
        if i > 0 {
            text.push(',');
        }
        text.push_str(&format!(
            "{{\"id\":\"call_{i}\",\"result\":\"{}\"}}",
            "payload-".repeat(300)
        ));
    }
    text.push_str("],\"ts\":1}");
    text
}

/// 一条已经很大的消息才有补丁的价值；起步就是 10 个工具结果。
const START_TOOLS: usize = 10;

#[test]
fn growing_one_message_writes_small_patches_not_full_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript {
        entries: vec![entry("meta"), entry(big_message(START_TOOLS))],
    };
    log.append_transcript(&transcript).unwrap();
    let base_len = fs::metadata(&path).unwrap().len();

    let rounds = 30;
    for round in (START_TOOLS + 1)..(START_TOOLS + 1 + rounds) {
        transcript.entries[1] = entry(big_message(round));
        let event = log.append_transcript(&transcript).unwrap();
        assert_eq!(event.kind, "transcript_patch", "round {round}");
        assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    }
    // 整条消息约 2.4 KB * 31；30 次完整快照要写数百 KB 以上，补丁只写新增的那一段。
    let growth = fs::metadata(&path).unwrap().len() - base_len;
    let full_rewrite_cost: u64 = ((START_TOOLS + 1)..(START_TOOLS + 1 + rounds))
        .map(|r| (r as u64) * 2400)
        .sum();
    assert!(
        growth * 5 < full_rewrite_cost,
        "growth {growth} vs full rewrite {full_rewrite_cost}"
    );
    log.load_verified().unwrap();
}

#[test]
fn patch_and_snapshot_replay_to_identical_transcripts_across_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript {
        entries: vec![entry("meta"), entry(big_message(1))],
    };
    for round in 1..40 {
        transcript.entries[1] = entry(big_message(round));
        if round % 7 == 0 {
            transcript.entries.push(entry(format!("extra {round}")));
        }
        log.append_transcript(&transcript).unwrap();
    }
    let before = log.latest_transcript().unwrap().unwrap();
    assert_eq!(before, transcript);
    assert!(log.compact().unwrap());
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    transcript.entries[1] = entry(big_message(99));
    log.append_transcript(&transcript).unwrap();
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
}

#[test]
fn shrinking_or_retyped_entries_fall_back_to_full_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let log = SessionEventLog::new(dir.path().join("events.jsonl"));
    let mut transcript = Transcript {
        entries: vec![entry("a"), entry(big_message(3))],
    };
    log.append_transcript(&transcript).unwrap();
    transcript.entries.pop();
    assert_eq!(
        log.append_transcript(&transcript).unwrap().kind,
        "transcript_saved"
    );
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
}

#[test]
fn tampered_patch_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript {
        entries: vec![entry("a"), entry(big_message(2))],
    };
    log.append_transcript(&transcript).unwrap();
    transcript.entries[1] = entry(big_message(3));
    assert_eq!(
        log.append_transcript(&transcript).unwrap().kind,
        "transcript_patch"
    );
    let content = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let last = lines.last_mut().unwrap();
    assert!(last.contains("\"base_len\":2"));
    *last = last.replacen("\"base_len\":2", "\"base_len\":1", 1);
    fs::write(&path, lines.join("\n") + "\n").unwrap();
    assert!(log.latest_transcript().is_err());
}

#[test]
fn append_after_external_modification_does_not_use_stale_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = SessionEventLog::new(&path);
    let mut transcript = Transcript {
        entries: vec![entry("a"), entry(big_message(2))],
    };
    log.append_transcript(&transcript).unwrap();
    // 另一个进程（模拟）追加了一条自定义事件，缓存里的 sequence/校验和就过期了。
    log.append("custom", serde_json::json!({"x": 1})).unwrap();
    transcript.entries[1] = entry(big_message(3));
    log.append_transcript(&transcript).unwrap();
    assert_eq!(log.latest_transcript().unwrap().unwrap(), transcript);
    log.load_verified().unwrap();
}
