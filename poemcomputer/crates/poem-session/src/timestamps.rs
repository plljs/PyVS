//! Historical timestamps must never depend on when a record is read.
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::Path;

/// Zero is the legacy-compatible sentinel for an unknown timestamp.
/// Accept Unix seconds, Unix milliseconds and RFC3339, including numeric strings.
pub fn parse_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    let number = match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => {
            if let Ok(date) = DateTime::parse_from_rfc3339(text.trim()) {
                return (date.timestamp() > 0).then(|| date.with_timezone(&Utc));
            }
            text.trim().parse::<i64>().ok()
        }
        _ => None,
    }?;
    if number <= 0 {
        return None;
    }
    if number > 10_000_000_000 {
        DateTime::from_timestamp_millis(number)
    } else {
        DateTime::from_timestamp(number, 0)
    }
}

pub fn take_timestamp_seconds(
    object: &mut serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<u64> {
    let mut parsed = None;
    for key in keys {
        if let Some(value) = object.remove(*key) {
            if parsed.is_none() {
                parsed = parse_timestamp(&value);
            }
        }
    }
    parsed.map(|date| date.timestamp() as u64)
}

pub fn resolve_times(
    metadata: Option<(DateTime<Utc>, DateTime<Utc>)>,
    message_times: impl IntoIterator<Item = i64>,
    transcript_path: &Path,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let valid = |time: DateTime<Utc>| (time.timestamp() > 0).then_some(time);
    let mut times = message_times
        .into_iter()
        .filter(|time| *time > 0)
        .filter_map(DateTime::from_timestamp_millis);
    let first = times.next();
    let (first, last) = times.fold((first, first), |(first, last), time| {
        (
            Some(first.map_or(time, |first| first.min(time))),
            Some(last.map_or(time, |last| last.max(time))),
        )
    });
    let file = std::fs::metadata(transcript_path).ok();
    let modified = file
        .as_ref()
        .and_then(|file| file.modified().ok())
        .map(DateTime::<Utc>::from)
        .and_then(valid);
    let created = file
        .as_ref()
        .and_then(|file| file.created().ok())
        .map(DateTime::<Utc>::from)
        .and_then(valid);
    let metadata_created = metadata.and_then(|(created, _)| valid(created));
    let metadata_updated = metadata.and_then(|(_, updated)| valid(updated));
    let created = metadata_created
        .or(first)
        .or_else(|| {
            created.map(|created| modified.map_or(created, |modified| created.min(modified)))
        })
        .or(modified)
        .or(metadata_updated)
        .unwrap_or_default();
    let updated = metadata_updated.or(last).or(modified).unwrap_or(created);
    (created.min(updated), updated)
}

/// Read only explicit message timestamps. Do not treat event-log write times,
/// tool payload dates, or session metadata as message activity.
pub fn explicit_message_time(text: &str) -> Option<i64> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let is_message = value.get("role").is_some()
        || value.get("message").is_some()
        || matches!(
            value.get("type").and_then(|value| value.as_str()),
            Some("user" | "assistant")
        );
    if !is_message {
        return None;
    }
    let timestamp = value
        .get("metadata")
        .and_then(|value| value.get("timestamp"))
        .or_else(|| value.get("timestamp"))?;
    parse_timestamp(timestamp).map(|date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn historical_formats_have_the_same_time() {
        for value in [
            json!(1760000000),
            json!(1760000000000u64),
            json!("1760000000000"),
            json!("2025-10-09T08:53:20Z"),
        ] {
            assert_eq!(parse_timestamp(&value).unwrap().timestamp(), 1760000000);
        }
    }

    #[test]
    fn unknown_and_invalid_are_not_replaced_with_now() {
        for value in [
            Value::Null,
            json!(0),
            json!(-1),
            json!("invalid"),
            json!(u64::MAX),
        ] {
            assert!(parse_timestamp(&value).is_none());
        }
        let mut object = json!({"created_at":"bad","createdAt":1760000000000u64})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            take_timestamp_seconds(&mut object, &["created_at", "createdAt"]),
            Some(1760000000)
        );
        assert!(object.is_empty());
    }
}
