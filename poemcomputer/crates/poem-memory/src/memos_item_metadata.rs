//! MemOS TreeNode metadata defaults derived from textual/item.py.
use crate::memos::ItemMetadataModel;
use serde_json::{Value, json};

/// Explicit model construction preserves subclasses even when only extension fields identify them.
pub fn coerce_metadata_model(input: &Value, model: ItemMetadataModel) -> Result<Value, String> {
    if model == ItemMetadataModel::Auto {
        return coerce_item_metadata(input);
    }
    if model == ItemMetadataModel::Preference {
        return Ok(PreferenceTextualMemoryMetadata::from_dict_checked(input)?
            .as_value()
            .clone());
    }
    let fields = input.as_object().ok_or("metadata must be an object")?;
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    let mut metadata = if model == ItemMetadataModel::Base {
        base_defaults_at(&timestamp)
    } else {
        tree_defaults_at(&timestamp)
    };
    if model == ItemMetadataModel::Searched {
        metadata["relativity"] = Value::Null;
    }
    metadata.as_object_mut().unwrap().extend(fields.clone());
    if model == ItemMetadataModel::Base {
        validate_base_metadata(&mut metadata)?;
    } else {
        metadata["sources"] = coerce_sources(&metadata["sources"])?;
        validate_tree_metadata(&mut metadata)?;
        if model == ItemMetadataModel::Searched && !metadata["relativity"].is_null() {
            metadata["relativity"] = json!(
                coerce_float(&metadata["relativity"])
                    .ok_or("relativity must be a finite number")?
            );
        }
    }
    Ok(metadata)
}
fn resolved_model(metadata: &Value, model: ItemMetadataModel) -> ItemMetadataModel {
    if model != ItemMetadataModel::Auto {
        return model;
    }
    if metadata
        .get("relativity")
        .is_some_and(|value| !value.is_null())
    {
        ItemMetadataModel::Searched
    } else if ["sources", "memory_type", "embedding", "background", "usage"]
        .iter()
        .any(|key| metadata.get(*key).is_some())
    {
        ItemMetadataModel::Tree
    } else {
        ItemMetadataModel::Base
    }
}
/// Mirrors model_dump(exclude_none=True), pruning nested models but retaining plain dictionary None.
pub fn metadata_to_dict(input: &Value, model: ItemMetadataModel) -> Result<Value, String> {
    let mut metadata = coerce_metadata_model(input, model)?;
    let model = resolved_model(&metadata, model);
    metadata
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    let nested_fields = if matches!(model, ItemMetadataModel::Tree | ItemMetadataModel::Searched) {
        &["history", "sources"][..]
    } else {
        &["history"][..]
    };
    for field in nested_fields {
        if let Some(values) = metadata.get_mut(*field).and_then(Value::as_array_mut) {
            for value in values {
                if let Some(fields) = value.as_object_mut() {
                    fields.retain(|_, value| !value.is_null());
                }
            }
        }
    }
    Ok(metadata)
}
/// Base and Preference use all non-null fields; Tree and Searched exclude embedding.
pub fn metadata_to_python_string(
    input: &Value,
    model: ItemMetadataModel,
) -> Result<String, String> {
    let metadata = coerce_metadata_model(input, model)?;
    let model = resolved_model(&metadata, model);
    let metadata = metadata_to_dict(&metadata, model)?;
    Ok(metadata
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, _)| {
            !(matches!(model, ItemMetadataModel::Tree | ItemMetadataModel::Searched)
                && key.as_str() == "embedding")
        })
        .map(|(key, value)| format!("{key}={}", model_python_text(value, false)))
        .collect::<Vec<_>>()
        .join(", "))
}
/// SourceMessage inherits Pydantic's field repr, including null defaults and quoted strings.
pub fn source_to_python_string(input: &Value) -> Result<String, String> {
    let fields = source_message(
        input
            .as_object()
            .ok_or("source message must be an object")?,
    )?;
    Ok(model_field_repr(&fields))
}
pub fn source_to_dict(input: &Value) -> Result<Value, String> {
    let mut value = source_message(
        input
            .as_object()
            .ok_or("source message must be an object")?,
    )?;
    value
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    Ok(value)
}
/// ArchivedTextualMemory inherits Pydantic's repr and ignores unknown fields.
pub fn archived_memory_to_python_string(input: &Value) -> Result<String, String> {
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    Ok(model_field_repr(&archived_memory_at(input, &timestamp)?))
}
pub fn archived_memory_to_dict(input: &Value) -> Result<Value, String> {
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    let mut value = archived_memory_at(input, &timestamp)?;
    value
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    Ok(value)
}
fn model_field_repr(value: &Value) -> String {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| format!("{key}={}", model_python_text(value, true)))
        .collect::<Vec<_>>()
        .join(" ")
}
fn model_python_text(value: &Value, nested: bool) -> String {
    match value {
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|value| model_python_text(value, true))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    model_python_text(&json!(key), true),
                    model_python_text(value, true)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Number(number) if number.is_f64() => {
            python_float_repr(number.as_f64().unwrap(), &number.to_string())
        }
        Value::String(text) if nested => python_string_repr(text),
        _ => crate::memos_text_content::python_text(value, nested),
    }
}
fn python_string_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut output = quote.to_string();
    static PRINTABLE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let printable = PRINTABLE.get_or_init(|| {
        regex::Regex::new(r"^[\p{L}\p{M}\p{N}\p{P}\p{S}]$").expect("printable unicode regex")
    });
    for character in text.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character if character == quote => {
                output.push('\\');
                output.push(character);
            }
            ' ' => output.push(' '),
            character if !printable.is_match(character.encode_utf8(&mut [0; 4])) => {
                let code = character as u32;
                if code <= 0xff {
                    output.push_str(&format!("\\x{code:02x}"));
                } else if code <= 0xffff {
                    output.push_str(&format!("\\u{code:04x}"));
                } else {
                    output.push_str(&format!("\\U{code:08x}"));
                }
            }
            character => output.push(character),
        }
    }
    output.push(quote);
    output
}
fn python_float_repr(value: f64, shortest: &str) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    if value.abs() >= 1e-4 && value.abs() < 1e16 {
        if !shortest.contains(['e', 'E']) {
            return if shortest.contains('.') {
                shortest.into()
            } else {
                format!("{shortest}.0")
            };
        }
        let (mantissa, exponent) = shortest.split_once(['e', 'E']).unwrap();
        let exponent = exponent.parse::<i32>().unwrap();
        let negative = mantissa.starts_with('-');
        let mantissa = mantissa.trim_start_matches('-');
        let decimal = mantissa.find('.').unwrap_or(mantissa.len()) as i32 + exponent;
        let digits = mantissa.replace('.', "");
        let fixed = if decimal <= 0 {
            format!("0.{}{}", "0".repeat((-decimal) as usize), digits)
        } else if decimal as usize >= digits.len() {
            format!(
                "{}{}.0",
                digits,
                "0".repeat(decimal as usize - digits.len())
            )
        } else {
            format!(
                "{}.{}",
                &digits[..decimal as usize],
                &digits[decimal as usize..]
            )
        };
        return format!("{}{fixed}", if negative { "-" } else { "" });
    }
    let (mantissa, exponent) = if let Some((mantissa, exponent)) = shortest.split_once(['e', 'E']) {
        (
            mantissa.trim_end_matches(".0").to_owned(),
            exponent.parse::<i32>().unwrap(),
        )
    } else {
        let negative = shortest.starts_with('-');
        let text = shortest.trim_start_matches('-');
        let decimal = text.find('.').unwrap_or(text.len());
        let digits = text.replace('.', "");
        let first = digits.find(|character| character != '0').unwrap();
        let significant = digits[first..].trim_end_matches('0');
        let mantissa = if significant.len() == 1 {
            significant.to_owned()
        } else {
            format!("{}.{}", &significant[..1], &significant[1..])
        };
        (
            format!("{}{mantissa}", if negative { "-" } else { "" }),
            decimal as i32 - first as i32 - 1,
        )
    };
    format!(
        "{mantissa}e{}{:02}",
        if exponent < 0 { '-' } else { '+' },
        exponent.unsigned_abs()
    )
}
/// Caller supplies the creation instant so replay and tests retain their original time.
pub fn tree_defaults_at(timestamp: &str) -> Value {
    json!({"user_id":null,"session_id":null,"status":"activated","is_fast":null,"evolve_to":[],"version":1,"history":[],"working_binding":null,"type":null,"key":null,"confidence":null,"source":null,"tags":null,"visibility":null,"updated_at":timestamp,"info":null,"internal_info":null,"covered_history":null,"memory_type":"WorkingMemory","sources":null,"embedding":null,"created_at":timestamp,"usage":[],"background":"","file_ids":[]})
}
pub fn base_defaults_at(timestamp: &str) -> Value {
    let mut metadata = tree_defaults_at(timestamp);
    for key in [
        "memory_type",
        "sources",
        "embedding",
        "created_at",
        "usage",
        "background",
        "file_ids",
    ] {
        metadata.as_object_mut().unwrap().remove(key);
    }
    metadata
}
/// Select the metadata model using upstream TextualMemoryItem._coerce_metadata.
pub fn coerce_item_metadata(input: &Value) -> Result<Value, String> {
    let input = input.as_object().ok_or("item metadata must be an object")?;
    let mut fields = input
        .get("metadata")
        .and_then(Value::as_object)
        .unwrap_or(input)
        .clone();
    fields.shift_remove("id");
    fields.shift_remove("memory");
    let searched = fields
        .get("relativity")
        .is_some_and(|value| !value.is_null());
    let tree = searched
        || ["sources", "memory_type", "embedding", "background", "usage"]
            .iter()
            .any(|key| fields.contains_key(*key));
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    let mut metadata = if tree {
        tree_defaults_at(&timestamp)
    } else {
        base_defaults_at(&timestamp)
    };
    metadata.as_object_mut().unwrap().extend(fields);
    if let Some(sources) = metadata.get("sources") {
        let sources = coerce_sources(sources)?;
        metadata["sources"] = sources;
    }
    if tree {
        validate_tree_metadata(&mut metadata)?;
    } else {
        validate_base_metadata(&mut metadata)?;
    }
    if searched {
        metadata["relativity"] = json!(
            coerce_float(&metadata["relativity"]).ok_or("relativity must be a finite number")?
        );
    }
    Ok(metadata)
}
/// Base metadata allows arbitrary extensions, including names declared only by subclasses.
fn validate_base_metadata(metadata: &mut Value) -> Result<(), String> {
    let mut staged = metadata.clone();
    let object = staged.as_object_mut().ok_or("metadata must be an object")?;
    object.retain(|key, _| {
        !matches!(
            key.as_str(),
            "memory_type"
                | "sources"
                | "embedding"
                | "created_at"
                | "usage"
                | "background"
                | "file_ids"
        )
    });
    validate_tree_metadata(&mut staged)?;
    metadata
        .as_object_mut()
        .unwrap()
        .extend(staged.as_object().unwrap().clone());
    Ok(())
}

/// Explicit counterpart of upstream PreferenceTextualMemoryMetadata construction.
/// Item dictionaries still follow upstream's base/tree selection, rather than inferring this model.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(transparent)]
pub struct PreferenceTextualMemoryMetadata(Value);
impl std::fmt::Display for PreferenceTextualMemoryMetadata {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            &metadata_to_python_string(&self.0, ItemMetadataModel::Preference)
                .map_err(|_| std::fmt::Error)?,
        )
    }
}
impl<'de> serde::Deserialize<'de> for PreferenceTextualMemoryMetadata {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = <Value as serde::Deserialize>::deserialize(deserializer)?;
        Self::from_dict_checked(&input).map_err(serde::de::Error::custom)
    }
}
impl PreferenceTextualMemoryMetadata {
    pub fn from_dict_checked(input: &Value) -> Result<Self, String> {
        let timestamp = chrono::Local::now()
            .naive_local()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        Self::from_dict_at(input, &timestamp)
    }
    pub fn from_dict_at(input: &Value, timestamp: &str) -> Result<Self, String> {
        let fields = input
            .as_object()
            .ok_or("preference metadata must be an object")?;
        let mut metadata = base_defaults_at(timestamp);
        metadata.as_object_mut().unwrap().extend(json!({"preference_type":"explicit_preference","dialog_id":null,"original_text":null,"embedding":null,"preference":null,"created_at":null,"mem_cube_id":null,"score":null}).as_object().unwrap().clone());
        metadata.as_object_mut().unwrap().extend(fields.clone());
        validate_base_metadata(&mut metadata)?;
        if !metadata["preference_type"]
            .as_str()
            .is_some_and(|value| matches!(value, "explicit_preference" | "implicit_preference"))
        {
            return Err("invalid preference_type".into());
        }
        for field in [
            "dialog_id",
            "original_text",
            "preference",
            "created_at",
            "mem_cube_id",
        ] {
            if !metadata[field].is_null() && !metadata[field].is_string() {
                return Err(format!("preference {field} must be a string or null"));
            }
        }
        if !metadata["score"].is_null() {
            metadata["score"] = json!(
                coerce_float(&metadata["score"])
                    .ok_or("preference score must be a number or null")?
            );
        }
        if !metadata["embedding"].is_null() {
            let values = metadata["embedding"]
                .as_array()
                .ok_or("preference embedding must be a numeric list or null")?;
            let values = values
                .iter()
                .map(|value| {
                    coerce_float(value).ok_or("preference embedding entries must be numbers")
                })
                .collect::<Result<Vec<_>, _>>()?;
            metadata["embedding"] = json!(values);
        }
        Ok(Self(metadata))
    }
    pub fn as_value(&self) -> &Value {
        &self.0
    }
    pub fn to_dict(&self) -> Value {
        let mut value = self.0.clone();
        value
            .as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        if let Some(history) = value.get_mut("history").and_then(Value::as_array_mut) {
            for archive in history {
                archive
                    .as_object_mut()
                    .unwrap()
                    .retain(|_, value| !value.is_null());
            }
        }
        value
    }
}
/// Overlay explicit parser fields while retaining upstream inherited defaults.
pub fn tree_metadata(fields: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    let mut metadata = tree_defaults_at(&timestamp);
    metadata
        .as_object_mut()
        .expect("tree metadata object")
        .extend(fields.clone());
    if let Some(sources) = fields.get("sources") {
        metadata["sources"] = coerce_sources(sources)?;
    }
    validate_tree_metadata(&mut metadata)?;
    Ok(metadata)
}
/// SourceMessage preserves arbitrary provenance while validating declared fields.
pub fn source_message(fields: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let mut source = json!({"type":"chat","role":null,"chat_time":null,"message_id":null,"content":null,"doc_path":null,"file_info":null,"image_info":null});
    source
        .as_object_mut()
        .expect("source object")
        .extend(fields.clone());
    for field in [
        "type",
        "role",
        "chat_time",
        "message_id",
        "content",
        "doc_path",
    ] {
        if !source[field].is_null() && !source[field].is_string() {
            return Err(format!("source {field} must be a string or null"));
        }
    }
    if source["role"]
        .as_str()
        .is_some_and(|role| !matches!(role, "user" | "assistant" | "system" | "tool"))
    {
        return Err("source role must be user, assistant, system or tool".into());
    }
    for field in ["file_info", "image_info"] {
        if !source[field].is_null() && !source[field].is_object() {
            return Err(format!("source {field} must be an object"));
        }
    }
    Ok(source)
}
/// TreeNode coerce_sources retains upstream legacy string-list splitting semantics.
pub fn coerce_sources(value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let items = match value {
        Value::Array(items) => items.clone(),
        Value::String(text) => {
            let stripped = text.trim();
            if stripped.starts_with('[') && stripped.ends_with(']') {
                let body = stripped[1..stripped.len() - 1].trim();
                if body.is_empty() {
                    Vec::new()
                } else {
                    body.split(',').map(|item| json!(item.trim())).collect()
                }
            } else {
                vec![value.clone()]
            }
        }
        _ => return Err("sources must be a list".into()),
    };
    let mut sources = Vec::new();
    for item in items {
        let mut fields = match item {
            Value::Object(fields) => fields,
            Value::String(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(fields)) => fields,
                _ => json!({"type":"doc","content":text})
                    .as_object()
                    .unwrap()
                    .clone(),
            },
            item => {
                json!({"type":"doc","content":crate::memos_text_content::python_text(&item,false)})
                    .as_object()
                    .unwrap()
                    .clone()
            }
        };
        if fields.get("type").is_none_or(Value::is_null) {
            let kind = if fields
                .get("role")
                .and_then(Value::as_str)
                .is_some_and(|role| matches!(role, "user" | "assistant" | "system"))
            {
                "chat"
            } else {
                "doc"
            };
            fields.insert("type".into(), json!(kind));
        }
        sources.push(source_message(&fields)?);
    }
    Ok(json!(sources))
}
/// Validate declared TreeNode fields; extension metadata is retained.
pub fn validate_tree_metadata(metadata: &mut Value) -> Result<(), String> {
    let mut staged = metadata.clone();
    validate_tree_metadata_inner(&mut staged)?;
    *metadata = staged;
    Ok(())
}
fn validate_tree_metadata_inner(metadata: &mut Value) -> Result<(), String> {
    let object = metadata
        .as_object_mut()
        .ok_or("tree metadata must be an object")?;
    for field in [
        "user_id",
        "session_id",
        "working_binding",
        "type",
        "key",
        "updated_at",
        "created_at",
        "background",
    ] {
        if object
            .get(field)
            .is_some_and(|value| !value.is_null() && !value.is_string())
        {
            return Err(format!("metadata {field} must be a string or null"));
        }
    }
    for (field, allowed, nullable) in [
        (
            "status",
            &["activated", "resolving", "archived", "deleted"][..],
            true,
        ),
        (
            "source",
            &["conversation", "retrieved", "web", "file", "system"][..],
            true,
        ),
        ("visibility", &["private", "public", "session"][..], true),
        (
            "memory_type",
            &[
                "WorkingMemory",
                "LongTermMemory",
                "UserMemory",
                "OuterMemory",
                "ToolSchemaMemory",
                "ToolTrajectoryMemory",
                "RawFileMemory",
                "SkillMemory",
                "PreferenceMemory",
                "Context",
            ][..],
            false,
        ),
    ] {
        if let Some(value) = object.get(field) {
            if !(nullable && value.is_null())
                && !value.as_str().is_some_and(|value| allowed.contains(&value))
            {
                return Err(format!("invalid metadata {field}"));
            }
        }
    }
    for (field, nullable) in [
        ("evolve_to", false),
        ("usage", false),
        ("tags", true),
        ("file_ids", true),
    ] {
        if let Some(value) = object.get(field) {
            if nullable && value.is_null() {
                continue;
            }
            if !value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
            {
                return Err(format!("metadata {field} must be a string list"));
            }
        }
    }
    for field in ["info", "internal_info"] {
        if object
            .get(field)
            .is_some_and(|value| !value.is_null() && !value.is_object())
        {
            return Err(format!("metadata {field} must be an object or null"));
        }
    }
    if let Some(value) = object.get("version") {
        let version = coerce_integer(value).ok_or("metadata version must be an integer")?;
        object.insert("version".into(), json!(version));
    }
    if let Some(history) = object.get("history") {
        let history = history
            .as_array()
            .ok_or("metadata history must be a list")?;
        let timestamp = chrono::Local::now()
            .naive_local()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let normalized = history
            .iter()
            .map(|entry| archived_memory_at(entry, &timestamp))
            .collect::<Result<Vec<_>, _>>()?;
        object.insert("history".into(), json!(normalized));
    }

    if let Some(value) = object.get("is_fast") {
        if !value.is_null() {
            let flag = coerce_bool(value).ok_or("metadata is_fast must be boolean or null")?;
            object.insert("is_fast".into(), json!(flag));
        }
    }
    if let Some(value) = object.get("confidence") {
        if !value.is_null() {
            let number =
                coerce_float(value).ok_or("metadata confidence must be a finite number or null")?;
            object.insert("confidence".into(), json!(number));
        }
    }
    if let Some(value) = object.get("embedding") {
        if !value.is_null() {
            let values = value
                .as_array()
                .ok_or("metadata embedding must be a numeric list or null")?;
            let normalized = values
                .iter()
                .map(|value| {
                    coerce_float(value).ok_or("metadata embedding entries must be finite numbers")
                })
                .collect::<Result<Vec<_>, _>>()?;
            object.insert("embedding".into(), json!(normalized));
        }
    }
    Ok(())
}
fn coerce_float(value: &Value) -> Option<f64> {
    let value = match value {
        Value::Number(value) => value.as_f64(),
        Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        Value::String(value) => value.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    value.is_finite().then_some(value)
}
fn coerce_integer_text(value: &str) -> Option<i64> {
    static INTEGER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = INTEGER.get_or_init(|| {
        regex::Regex::new(r"^[+-]?[0-9]+(?:_[0-9]+)*(?:\.0+)?$")
            .expect("integer normalization regex")
    });
    let value = value.trim();
    if !pattern.is_match(value) {
        return None;
    }
    let integer = value.split('.').next()?.replace('_', "");
    integer.parse().ok()
}
fn coerce_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(value) => Some(i64::from(*value)),
        Value::String(value) => coerce_integer_text(value),
        Value::Number(value) => value.as_i64().or_else(|| {
            value
                .as_f64()
                .filter(|number| {
                    number.fract() == 0.0 && *number >= i64::MIN as f64 && *number < i64::MAX as f64
                })
                .map(|number| number as i64)
        }),
        _ => None,
    }
}
fn coerce_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        Value::Number(value) => match value.as_f64() {
            Some(0.0) => Some(false),
            Some(1.0) => Some(true),
            _ => None,
        },
        Value::String(value) => match value.to_lowercase().as_str() {
            "0" | "off" | "f" | "false" | "n" | "no" => Some(false),
            "1" | "on" | "t" | "true" | "y" | "yes" => Some(true),
            _ => None,
        },
        _ => None,
    }
}
/// ArchivedTextualMemory ignores unknown fields, unlike extensible tree metadata.
pub fn archived_memory_at(fields: &Value, timestamp: &str) -> Result<Value, String> {
    let fields = fields
        .as_object()
        .ok_or("archived memory must be an object")?;
    let mut archived = json!({"version":1,"is_fast":false,"memory":"","update_type":"unrelated","archived_memory_id":null,"created_at":timestamp,"timespec":null,"memory_form":null});
    for (key, value) in fields {
        if archived.get(key).is_some() {
            archived[key] = value.clone();
        }
    }
    archived["version"] =
        json!(coerce_integer(&archived["version"]).ok_or("archived version must be an integer")?);
    archived["is_fast"] =
        json!(coerce_bool(&archived["is_fast"]).ok_or("archived is_fast must be boolean")?);
    for field in ["memory", "archived_memory_id", "created_at"] {
        if !archived[field].is_null() && !archived[field].is_string() {
            return Err(format!("archived {field} must be a string or null"));
        }
    }
    if !archived["update_type"].as_str().is_some_and(|value| {
        matches!(
            value,
            "conflict" | "duplicate" | "extract" | "unrelated" | "feedback"
        )
    }) {
        return Err("invalid archived update_type".into());
    }
    if !archived["timespec"].is_null() && !archived["timespec"].is_object() {
        return Err("archived timespec must be an object or null".into());
    }
    if !archived["memory_form"].is_null()
        && !archived["memory_form"]
            .as_str()
            .is_some_and(|value| matches!(value, "state" | "event"))
    {
        return Err("invalid archived memory_form".into());
    }
    Ok(archived)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_match_independent_upstream_ast_fixture_and_roundtrip() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-tree-metadata-defaults.json"
        ))
        .unwrap();
        let actual = tree_defaults_at(fixture["timestamp"].as_str().unwrap());
        assert_eq!(actual, fixture["defaults"]);
        let mut item = crate::memos::TextualMemoryItem::new("fact");
        item.metadata = actual.clone();
        let restored: crate::memos::TextualMemoryItem =
            serde_json::from_str(&serde_json::to_string(&item).unwrap()).unwrap();
        assert_eq!(restored.metadata, actual);
        assert_eq!(restored.id, item.id);
    }
}

#[cfg(test)]
mod preference_model_tests {
    use super::*;
    #[test]
    fn explicit_preference_models_match_executed_upstream_pydantic() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-preference-model.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let model = PreferenceTextualMemoryMetadata::from_dict_at(
                &case["input"],
                fixture["timestamp"].as_str().unwrap(),
            )
            .unwrap();
            assert_eq!(model.as_value(), &case["expected"]);
            assert_eq!(model.to_dict(), case["dict"]);
            let restored: PreferenceTextualMemoryMetadata =
                serde_json::from_value(case["input"].clone()).unwrap();
            assert_eq!(restored.as_value(), &case["expected"]);
        }
        for invalid in fixture["invalid"].as_array().unwrap() {
            assert!(
                PreferenceTextualMemoryMetadata::from_dict_checked(invalid).is_err(),
                "{invalid}"
            );
            assert!(
                serde_json::from_value::<PreferenceTextualMemoryMetadata>(invalid.clone()).is_err(),
                "{invalid}"
            );
        }
    }
    #[test]
    fn item_dictionary_selection_preserves_base_extension_fields() {
        let fields = json!({"created_at":42,"file_ids":false,"preference_type":"anything","score":{},"updated_at":null});
        let metadata = coerce_item_metadata(&fields).unwrap();
        assert_eq!(metadata["created_at"], 42);
        assert_eq!(metadata["file_ids"], false);
        assert_eq!(metadata["score"], json!({}));
        assert!(metadata.get("memory_type").is_none());
        let metadata =
            coerce_item_metadata(&json!({"embedding":null,"preference_type":"anything"})).unwrap();
        assert_eq!(metadata["memory_type"], "WorkingMemory");
        assert_eq!(metadata["preference_type"], "anything");
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;
    #[test]
    fn source_defaults_match_upstream_and_preserve_extras() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-source-message-defaults.json"
        ))
        .unwrap();
        assert_eq!(
            source_message(&Default::default()).unwrap(),
            fixture["defaults"]
        );
        let original = json!({"role":"user","content":"tea","type":null,"custom":{"page":7}});
        let result = source_message(original.as_object().unwrap()).unwrap();
        assert!(result["type"].is_null());
        assert_eq!(result["custom"], original["custom"]);
        assert_eq!(result["content"], "tea");
        assert!(result["message_id"].is_null());
        assert!(original.get("message_id").is_none());
        let restored: Value =
            serde_json::from_str(&serde_json::to_string(&result).unwrap()).unwrap();
        assert_eq!(restored, result);
    }
    #[test]
    fn malformed_declared_fields_are_rejected() {
        for value in [
            json!({"role":"USER"}),
            json!({"content":12}),
            json!({"file_info":[]}),
            json!({"message_id":false}),
            json!({"doc_path":42}),
        ] {
            assert!(source_message(value.as_object().unwrap()).is_err());
        }
    }
}

#[cfg(test)]
mod coercion_tests {
    use super::*;
    #[test]
    fn valid_sources_match_executed_upstream_coercion_fixture() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-source-coercion.json"))
                .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            assert_eq!(
                coerce_sources(&case["input"]).unwrap(),
                case["expected"],
                "{}",
                case["input"]
            );
        }
    }
    #[test]
    fn invalid_collections_and_records_fail_without_mutation() {
        for value in [
            json!(42),
            json!({"content":"no list"}),
            json!([{"role":"invalid","content":"bad"}]),
            json!([{"role":"user","content":42}]),
        ] {
            let before = value.clone();
            assert!(coerce_sources(&value).is_err());
            assert_eq!(value, before);
        }
        let fields = json!({"memory_type":"UserMemory","sources":[{"role":"user","content":"tea","custom":true}]});
        let metadata = tree_metadata(fields.as_object().unwrap()).unwrap();
        assert_eq!(metadata["sources"][0]["type"], "chat");
        assert!(metadata["sources"][0]["message_id"].is_null());
        assert_eq!(metadata["sources"][0]["custom"], true);
        assert!(fields["sources"][0].get("type").is_none());
    }
}

#[cfg(test)]
mod tree_validation_tests {
    use super::*;
    #[test]
    fn declared_fields_reject_invalid_shapes_but_keep_extensions() {
        for value in [
            json!({"status":"unknown"}),
            json!({"memory_type":null}),
            json!({"visibility":"all"}),
            json!({"source":"custom"}),
            json!({"usage":null}),
            json!({"tags":[1]}),
            json!({"internal_info":[]}),
            json!({"history":{}}),
            json!({"version":1.5}),
            json!({"user_id":42}),
        ] {
            assert!(
                tree_metadata(value.as_object().unwrap()).is_err(),
                "{value}"
            );
        }
        let metadata=tree_metadata(json!({"memory_type":"PreferenceMemory","version":"2","tags":null,"custom":{"scope":"local"}}).as_object().unwrap()).unwrap();
        assert_eq!(metadata["version"], 2);
        assert!(metadata["tags"].is_null());
        assert_eq!(metadata["custom"]["scope"], "local");
    }
    #[test]
    fn upstream_integer_coercions_keep_negative_and_boolean_versions() {
        for (value, expected) in [
            (json!(-1), -1),
            (json!(true), 1),
            (json!(2.0), 2),
            (json!(" 3 "), 3),
        ] {
            let metadata = tree_metadata(json!({"version":value}).as_object().unwrap()).unwrap();
            assert_eq!(metadata["version"], expected);
        }
    }
}

#[cfg(test)]
mod archived_tests {
    use super::*;
    #[test]
    fn archived_defaults_match_upstream_and_ignore_extensions() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-archived-defaults.json"
        ))
        .unwrap();
        assert_eq!(
            archived_memory_at(&json!({}), fixture["timestamp"].as_str().unwrap()).unwrap(),
            fixture["defaults"]
        );
        let entry=archived_memory_at(&json!({"version":"2","is_fast":"YES","memory":"old fact","created_at":null,"custom":"ignored","timespec":{"from":"today"},"memory_form":"event"}),"now").unwrap();
        assert_eq!(entry["version"], 2);
        assert_eq!(entry["is_fast"], true);
        assert!(entry["created_at"].is_null());
        assert!(entry.get("custom").is_none());
        assert_eq!(entry["timespec"]["from"], "today");
    }
    #[test]
    fn history_validation_normalizes_and_preserves_input_on_failure() {
        let fields = json!({"version":"3","history":[{"memory":"old fact","version":"2","is_fast":0,"update_type":"feedback","archived_memory_id":"old-id"}]});
        let metadata = tree_metadata(fields.as_object().unwrap()).unwrap();
        assert_eq!(metadata["history"][0]["version"], 2);
        assert_eq!(metadata["history"][0]["is_fast"], false);
        assert_eq!(metadata["history"][0]["archived_memory_id"], "old-id");
        assert!(metadata["history"][0]["created_at"].is_string());
        let mut bad =
            json!({"version":"3","history":[{"memory":"valid"},{"update_type":"invalid"}]});
        let before = bad.clone();
        assert!(validate_tree_metadata(&mut bad).is_err());
        assert_eq!(bad, before);
    }
    #[test]
    fn malformed_archived_fields_reject() {
        for value in [
            json!("text"),
            json!({"version":null}),
            json!({"is_fast":null}),
            json!({"is_fast":2}),
            json!({"memory":42}),
            json!({"timespec":[]}),
            json!({"memory_form":"invalid"}),
            json!({"update_type":null}),
        ] {
            assert!(archived_memory_at(&value, "now").is_err(), "{value}");
        }
    }
}

#[cfg(test)]
mod numeric_metadata_tests {
    use super::*;
    #[test]
    fn boolean_confidence_and_vector_coercions_preserve_upstream_shape() {
        let metadata=tree_metadata(json!({"is_fast":"YES","confidence":"150.5","embedding":["0.5",2,true],"custom":"retained"}).as_object().unwrap()).unwrap();
        assert_eq!(metadata["is_fast"], true);
        assert_eq!(metadata["confidence"], 150.5);
        assert_eq!(metadata["embedding"], json!([0.5, 2.0, 1.0]));
        assert_eq!(metadata["custom"], "retained");
        let nullable = tree_metadata(
            json!({"is_fast":null,"confidence":null,"embedding":null})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert!(
            nullable["is_fast"].is_null()
                && nullable["confidence"].is_null()
                && nullable["embedding"].is_null()
        );
        let empty =
            tree_metadata(json!({"embedding":[],"confidence":-5}).as_object().unwrap()).unwrap();
        assert_eq!(empty["embedding"], json!([]));
        assert_eq!(empty["confidence"], -5.0);
    }
    #[test]
    fn invalid_numeric_values_fail_without_partial_normalization() {
        for fields in [
            json!({"is_fast":" true "}),
            json!({"is_fast":2}),
            json!({"confidence":"NaN"}),
            json!({"embedding":["1",null]}),
            json!({"embedding":"[1]"}),
            json!({"confidence":{}}),
        ] {
            let mut value = fields.clone();
            assert!(validate_tree_metadata(&mut value).is_err(), "{fields}");
            assert_eq!(value, fields);
        }
    }
}

#[cfg(test)]
mod pydantic_reference_tests {
    use super::*;
    #[test]
    fn finite_numeric_metadata_matches_actual_upstream_model_dump() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-pydantic-metadata-numerics.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            assert_eq!(
                tree_metadata(case["input"].as_object().unwrap()).unwrap(),
                case["expected"],
                "{}",
                case["input"]
            );
        }
    }
}

#[cfg(test)]
mod integer_text_tests {
    use super::*;
    #[test]
    fn exact_version_strings_match_actual_pydantic_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-pydantic-integer-strings.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let result = tree_metadata(json!({"version":case["input"]}).as_object().unwrap());
            if case["reject"] == true {
                assert!(result.is_err(), "{}", case["input"]);
            } else {
                assert_eq!(
                    result.unwrap()["version"],
                    case["expected"],
                    "{}",
                    case["input"]
                );
            }
        }
    }
}
