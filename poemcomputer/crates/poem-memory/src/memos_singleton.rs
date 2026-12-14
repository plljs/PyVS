//! Native temporal-field filtering and stable factory cache identities from MemOS.
use serde_json::Value;
const TEMPORAL: &[&str] = &[
    "created_at",
    "updated_at",
    "timestamp",
    "time",
    "date",
    "created_time",
    "updated_time",
    "last_modified",
    "modified_at",
    "start_time",
    "end_time",
    "execution_time",
    "run_time",
];
pub fn filter_temporal(value: &Value) -> Result<Value, String> {
    filter(value, 0)
}
fn filter(value: &Value, depth: usize) -> Result<Value, String> {
    if depth > 128 {
        return Err("factory configuration nesting exceeds limit".into());
    }
    match value {
        Value::Object(values) => {
            let mut filtered = serde_json::Map::new();
            for (key, value) in values {
                if !TEMPORAL.contains(&key.to_lowercase().as_str()) {
                    filtered.insert(key.clone(), filter(value, depth + 1)?);
                }
            }
            Ok(Value::Object(filtered))
        }
        Value::Array(values) => Ok(Value::Array(
            values
                .iter()
                .map(|value| filter(value, depth + 1))
                .collect::<Result<_, _>>()?,
        )),
        _ => Ok(value.clone()),
    }
}
/// Object ordering is canonical for identity, independent of provenance/display order.
pub fn canonical_json(value: &Value) -> Result<String, String> {
    fn sort(value: &mut Value) {
        match value {
            Value::Object(values) => {
                for value in values.values_mut() {
                    sort(value);
                }
                values.sort_keys();
            }
            Value::Array(values) => {
                for value in values {
                    sort(value);
                }
            }
            _ => {}
        }
    }
    let mut value = value.clone();
    sort(&mut value);
    let encoded =
        serde_json::to_string(&value).map_err(|_| "factory configuration encoding failed")?;
    if encoded.len() > 1024 * 1024 {
        return Err("factory configuration exceeds 1 MiB".into());
    }
    Ok(encoded)
}
/// Native JSON fingerprint: same identity semantics, not Python JSON whitespace bytes.
pub fn cache_key(value: &Value) -> Result<String, String> {
    use md5::{Digest, Md5};
    let filtered = filter_temporal(value)?;
    let bytes = canonical_json(&filtered)?.into_bytes();
    Ok(format!("{:x}", Md5::digest(bytes)))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn filters_nested_lists_case_insensitively_and_preserves_behavior_settings() {
        let first = json!({"created_at":"old","model":"model","nested":[{"TIMESTAMP":1,"temperature":0.2,"timeout":30},{"date":"today","value":"中文"}]});
        let second = json!({"created_at":"new","model":"model","nested":[{"TIMESTAMP":9,"temperature":0.2,"timeout":30},{"date":"tomorrow","value":"中文"}]});
        assert_eq!(cache_key(&first).unwrap(), cache_key(&second).unwrap());
        assert_eq!(
            filter_temporal(&first).unwrap(),
            json!({"model":"model","nested":[{"temperature":0.2,"timeout":30},{"value":"中文"}]})
        );
        let mut different = second;
        different["nested"][0]["temperature"] = json!(0.5);
        assert_ne!(cache_key(&first).unwrap(), cache_key(&different).unwrap());
    }
}

#[cfg(test)]
mod identity_order_tests {
    use super::*;
    #[test]
    fn map_insertion_order_does_not_change_identity_but_array_order_does() {
        let first: Value =
            serde_json::from_str(r#"{"model":"x","nested":{"b":2,"a":1},"items":[1,2]}"#).unwrap();
        let second: Value =
            serde_json::from_str(r#"{"items":[1,2],"nested":{"a":1,"b":2},"model":"x"}"#).unwrap();
        assert_eq!(cache_key(&first).unwrap(), cache_key(&second).unwrap());
        let mut third = second.clone();
        third["items"] = serde_json::json!([2, 1]);
        assert_ne!(cache_key(&first).unwrap(), cache_key(&third).unwrap());
        assert_eq!(first.as_object().unwrap().keys().next().unwrap(), "model");
    }
}
