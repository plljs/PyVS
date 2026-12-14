//! Production-code smoke check: OS vault + encrypted disk + incremental event replay.
use poem_protocol::SessionId;
use poem_session::{SessionEventLog, Transcript, TranscriptEntry, private_storage};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("poem-encrypted-check-{}", uuid::Uuid::new_v4()));
    let session = root.join("example");
    std::fs::create_dir_all(&session)?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let projection = session.join("transcript.poemai.txt");
        std::fs::write(&projection, "private legacy conversation")?;
        assert_eq!(
            private_storage::read_to_string(&projection)?,
            "private legacy conversation"
        );
        assert!(
            !String::from_utf8_lossy(&std::fs::read(&projection)?)
                .contains("private legacy conversation")
        );
        private_storage::write_text(&projection, "private new conversation")?;
        assert_eq!(
            private_storage::read_to_string(&projection)?,
            "private new conversation"
        );

        let log = SessionEventLog::new(session.join("events.v1.jsonl"));
        let mut transcript = Transcript::default();
        transcript.entries.push(TranscriptEntry {
            kind: "message".into(),
            text: "private event one".into(),
        });
        log.append_transcript(&transcript)?;
        transcript.entries.push(TranscriptEntry {
            kind: "message".into(),
            text: "private event two".into(),
        });
        log.append_transcript(&transcript)?;
        assert_eq!(log.latest_transcript()?.unwrap(), transcript);
        assert_eq!(log.load_verified()?.len(), 2);
        assert!(!String::from_utf8_lossy(&std::fs::read(log.path())?).contains("private event"));
        log.compact()?;
        assert_eq!(log.latest_transcript()?.unwrap(), transcript);

        let legacy = root.join("legacy.json");
        std::fs::write(&legacy, r#"{"messages":["private legacy snapshot"]}"#)?;
        assert!(
            private_storage::read_legacy_snapshot(&legacy)?.contains("private legacy snapshot")
        );
        assert!(
            !String::from_utf8_lossy(&std::fs::read(&legacy)?).contains("private legacy snapshot")
        );
        assert!(
            private_storage::read_legacy_snapshot(&legacy)?.contains("private legacy snapshot")
        );

        let imported_id = SessionId::new("portable")?;
        let envelope = poem_session::SessionBundleEnvelope::seal(
            poem_session::SessionBundleV1::new(&imported_id, transcript.clone()),
        )?;
        let metadata = poem_session::SessionMetadata::new(imported_id.clone());
        let imported =
            poem_session::import_bundle_atomically(root.join("imported"), &envelope, &metadata)?;
        assert_eq!(
            poem_session::SessionBundleEnvelope::read_from(&imported.bundle_path)?,
            envelope
        );
        assert!(
            !String::from_utf8_lossy(&std::fs::read(&imported.bundle_path)?)
                .contains("private event")
        );
        let exported = root.join("bundle.v1.json");
        envelope.write_to(&exported)?;
        assert!(String::from_utf8_lossy(&std::fs::read(&exported)?).contains("private event"));
        assert_eq!(
            poem_session::SessionBundleEnvelope::read_from(&exported)?,
            envelope
        );

        let store = poem_session::SessionStorage::new(root.clone())?;
        let id = SessionId::new("queued")?;
        store.enqueue_transcript_entry(
            &id,
            &TranscriptEntry {
                kind: "message".into(),
                text: "private queued one".into(),
            },
        )?;
        store.flush_queued_jsonl()?;
        store.enqueue_transcript_entry(
            &id,
            &TranscriptEntry {
                kind: "message".into(),
                text: "private queued two".into(),
            },
        )?;
        store.flush_queued_jsonl()?;
        assert_eq!(store.load_transcript(&id)?.entries.len(), 2);
        assert!(
            !String::from_utf8_lossy(&std::fs::read(store.transcript_path(&id))?)
                .contains("private queued")
        );

        let mut bytes = std::fs::read(log.path())?;
        let i = bytes.len() - 4;
        bytes[i] ^= 1;
        std::fs::write(log.path(), bytes)?;
        assert!(log.load_verified().is_err());
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(root);
    result?;
    println!(
        "PASS: OS-vault encryption, legacy migration, incremental replay, queued writes, portable bundle import/export, tamper rejection"
    );
    Ok(())
}
