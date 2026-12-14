//! Shared deterministic recovery for both list entries and full sessions.
pub(super) use poem_session::timestamps::{explicit_message_time, resolve_times};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use std::path::Path;

    #[test]
    fn missing_data_remains_unknown() {
        assert_eq!(
            resolve_times(None, [], Path::new("missing-recency-file")),
            (DateTime::default(), DateTime::default())
        );
    }

    #[test]
    fn message_time_precedes_file_fallback_but_does_not_override_valid_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript");
        std::fs::write(&path, "old history").unwrap();
        let first = DateTime::from_timestamp(1760000000, 0).unwrap();
        let last = first + chrono::Duration::minutes(2);
        let times = [last.timestamp_millis(), first.timestamp_millis(), 0];
        assert_eq!(resolve_times(None, times, &path), (first, last));
        assert_eq!(
            resolve_times(Some((first, first)), times, &path),
            (first, first)
        );
        assert_eq!(
            resolve_times(
                Some((DateTime::default(), DateTime::default())),
                times,
                &path
            ),
            (first, last)
        );
    }

    #[test]
    fn file_fallback_is_stable_across_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript");
        std::fs::write(&path, "old history").unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let first = resolve_times(None, [], &path);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(resolve_times(None, [], &path), first);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
    }

    #[test]
    fn only_message_times_are_used() {
        assert_eq!(
            explicit_message_time(r#"{"role":"user","timestamp":1760000000000}"#),
            Some(1760000000000)
        );
        assert_eq!(
            explicit_message_time(
                r#"{"message":{"role":"assistant"},"metadata":{"timestamp":1760000000000}}"#
            ),
            Some(1760000000000)
        );
        assert!(
            explicit_message_time(r#"{"kind":"checkpoint","timestamp":1760000000000}"#).is_none()
        );
    }
}
