//! MCP elicitation 输入校验。
//!
//! 对齐 TS `utils/mcp/elicitationValidation.ts` 的同步纯校验逻辑。
//! 自然语言日期解析依赖模型调用，由上层服务注入，不在本 crate 内直接调用模型。

use serde_json::Value;

const MAX_SCHEMA_DEPTH: usize = 64;

/// 在暴露给模型之前校验 MCP 工具输入 schema。
///
/// MCP 工具 schema 必须是 JSON Schema 对象。布尔 schema 在嵌套位置仍然有效，
/// 但布尔根节点会被拒绝，因为 MCP 协议要求 `inputSchema` 是一个对象。
pub fn validate_json_schema_document(schema: &Value) -> Result<(), String> {
    if !schema.is_object() {
        return Err("MCP tool inputSchema must be a JSON Schema object".to_string());
    }
    validate_schema_node(schema, schema, "$", 0)
}

/// 校验 JSON 值是否符合 MCP 工具声明的输入 schema。
pub fn validate_json_schema_instance(instance: &Value, schema: &Value) -> Result<(), String> {
    validate_json_schema_document(schema)?;
    validate_instance_node(instance, schema, schema, "$", 0)
}

fn validate_schema_node(
    schema: &Value,
    root: &Value,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_SCHEMA_DEPTH {
        return Err(format!(
            "{path}: JSON Schema nesting exceeds {MAX_SCHEMA_DEPTH}"
        ));
    }
    if schema.is_boolean() {
        return Ok(());
    }
    let object = schema
        .as_object()
        .ok_or_else(|| format!("{path}: schema must be an object or boolean"))?;
    if let Some(reference) = object.get("$ref") {
        let reference = reference
            .as_str()
            .ok_or_else(|| format!("{path}.$ref must be a string"))?;
        let _target = resolve_local_ref(root, reference).ok_or_else(|| {
            format!("{path}: unsupported or unresolved schema reference {reference}")
        })?;
        // Definitions are structurally traversed below. Following references
        // here rejects valid recursive Pydantic schemas as excessive nesting.
        // Instance validation follows them against the actual bounded input.
    }
    if let Some(ty) = object.get("type") {
        let valid = ty.as_str().is_some_and(is_json_schema_type)
            || ty.as_array().is_some_and(|types| {
                !types.is_empty()
                    && types
                        .iter()
                        .all(|item| item.as_str().is_some_and(is_json_schema_type))
            });
        if !valid {
            return Err(format!(
                "{path}.type must contain supported JSON Schema types"
            ));
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf", "prefixItems"] {
        if let Some(children) = object.get(keyword) {
            let children = children
                .as_array()
                .ok_or_else(|| format!("{path}.{keyword} must be an array"))?;
            if keyword != "prefixItems" && children.is_empty() {
                return Err(format!("{path}.{keyword} must not be empty"));
            }
            for (index, child) in children.iter().enumerate() {
                validate_schema_node(
                    child,
                    root,
                    &format!("{path}.{keyword}[{index}]"),
                    depth + 1,
                )?;
            }
        }
    }
    for keyword in ["not", "items", "additionalProperties", "contains"] {
        if let Some(child) = object.get(keyword) {
            validate_schema_node(child, root, &format!("{path}.{keyword}"), depth + 1)?;
        }
    }
    for keyword in ["properties", "patternProperties", "$defs", "definitions"] {
        if let Some(children) = object.get(keyword) {
            let children = children
                .as_object()
                .ok_or_else(|| format!("{path}.{keyword} must be an object"))?;
            for (name, child) in children {
                validate_schema_node(child, root, &format!("{path}.{keyword}.{name}"), depth + 1)?;
            }
        }
    }
    if let Some(required) = object.get("required") {
        let required = required
            .as_array()
            .ok_or_else(|| format!("{path}.required must be an array"))?;
        if !required.iter().all(Value::is_string) {
            return Err(format!("{path}.required entries must be strings"));
        }
    }
    if let Some(pattern) = object.get("pattern") {
        let pattern = pattern
            .as_str()
            .ok_or_else(|| format!("{path}.pattern must be a string"))?;
        regex::Regex::new(pattern)
            .map_err(|error| format!("{path}.pattern is invalid: {error}"))?;
    }
    Ok(())
}

fn validate_instance_node(
    instance: &Value,
    schema: &Value,
    root: &Value,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_SCHEMA_DEPTH {
        return Err(format!(
            "{path}: validation nesting exceeds {MAX_SCHEMA_DEPTH}"
        ));
    }
    if let Some(allowed) = schema.as_bool() {
        return if allowed {
            Ok(())
        } else {
            Err(format!("{path}: rejected by false schema"))
        };
    }
    let object = schema
        .as_object()
        .ok_or_else(|| format!("{path}: invalid schema node"))?;
    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        let target = resolve_local_ref(root, reference)
            .ok_or_else(|| format!("{path}: unresolved schema reference {reference}"))?;
        validate_instance_node(instance, target, root, path, depth + 1)?;
    }
    if let Some(constant) = object.get("const")
        && instance != constant
    {
        return Err(format!("{path}: value does not match const"));
    }
    if let Some(values) = object.get("enum") {
        let values = values
            .as_array()
            .ok_or_else(|| format!("{path}: enum must be an array"))?;
        if !values.contains(instance) {
            return Err(format!("{path}: value is not in enum"));
        }
    }
    if let Some(types) = object.get("type")
        && !instance_matches_type(instance, types)
    {
        return Err(format!("{path}: value does not match schema type {types}"));
    }
    if let Some(all_of) = object.get("allOf").and_then(Value::as_array) {
        for child in all_of {
            validate_instance_node(instance, child, root, path, depth + 1)?;
        }
    }
    if let Some(any_of) = object.get("anyOf").and_then(Value::as_array)
        && !any_of
            .iter()
            .any(|child| validate_instance_node(instance, child, root, path, depth + 1).is_ok())
    {
        return Err(format!("{path}: value does not match anyOf"));
    }
    if let Some(one_of) = object.get("oneOf").and_then(Value::as_array) {
        let matches = one_of
            .iter()
            .filter(|child| validate_instance_node(instance, child, root, path, depth + 1).is_ok())
            .count();
        if matches != 1 {
            return Err(format!("{path}: value must match exactly one oneOf branch"));
        }
    }
    if let Some(not) = object.get("not")
        && validate_instance_node(instance, not, root, path, depth + 1).is_ok()
    {
        return Err(format!("{path}: value matches forbidden schema"));
    }
    match instance {
        Value::Object(value) => validate_object(value, object, root, path, depth + 1)?,
        Value::Array(value) => validate_array(value, object, root, path, depth + 1)?,
        Value::String(value) => validate_string_instance(value, object, path)?,
        Value::Number(value) => validate_number_instance(value, object, path)?,
        Value::Null | Value::Bool(_) => {}
    }
    Ok(())
}

fn validate_object(
    value: &serde_json::Map<String, Value>,
    schema: &serde_json::Map<String, Value>,
    root: &Value,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    check_size(value.len(), schema, "minProperties", "maxProperties", path)?;
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required.iter().filter_map(Value::as_str) {
            if !value.contains_key(name) {
                return Err(format!("{path}: missing required property {name}"));
            }
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    let patterns = schema.get("patternProperties").and_then(Value::as_object);
    for (name, item) in value {
        let child_path = format!("{path}.{}", escape_path(name));
        let mut matched = false;
        if let Some(child_schema) = properties.and_then(|items| items.get(name)) {
            validate_instance_node(item, child_schema, root, &child_path, depth)?;
            matched = true;
        }
        if let Some(patterns) = patterns {
            for (pattern, child_schema) in patterns {
                if regex::Regex::new(pattern)
                    .map_err(|error| format!("invalid pattern: {error}"))?
                    .is_match(name)
                {
                    validate_instance_node(item, child_schema, root, &child_path, depth)?;
                    matched = true;
                }
            }
        }
        if !matched {
            match schema.get("additionalProperties") {
                Some(Value::Bool(false)) => {
                    return Err(format!("{path}: additional property {name} is not allowed"));
                }
                Some(child_schema) if !child_schema.is_boolean() => {
                    validate_instance_node(item, child_schema, root, &child_path, depth)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn validate_array(
    value: &[Value],
    schema: &serde_json::Map<String, Value>,
    root: &Value,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    check_size(value.len(), schema, "minItems", "maxItems", path)?;
    if schema.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
        for (index, item) in value.iter().enumerate() {
            if value[..index].contains(item) {
                return Err(format!("{path}[{index}]: duplicate item is not allowed"));
            }
        }
    }
    let prefix = schema.get("prefixItems").and_then(Value::as_array);
    for (index, item) in value.iter().enumerate() {
        let child_schema = prefix
            .and_then(|items| items.get(index))
            .or_else(|| schema.get("items"));
        if let Some(child_schema) = child_schema {
            validate_instance_node(item, child_schema, root, &format!("{path}[{index}]"), depth)?;
        }
    }
    if let Some(contains) = schema.get("contains")
        && !value
            .iter()
            .any(|item| validate_instance_node(item, contains, root, path, depth).is_ok())
    {
        return Err(format!("{path}: no item matches contains"));
    }
    Ok(())
}

fn validate_string_instance(
    value: &str,
    schema: &serde_json::Map<String, Value>,
    path: &str,
) -> Result<(), String> {
    let length = value.chars().count();
    check_size(length, schema, "minLength", "maxLength", path)?;
    if let Some(pattern) = schema.get("pattern").and_then(Value::as_str)
        && !regex::Regex::new(pattern)
            .map_err(|error| format!("{path}: invalid pattern: {error}"))?
            .is_match(value)
    {
        return Err(format!("{path}: string does not match pattern"));
    }
    match schema.get("format").and_then(Value::as_str) {
        Some("email") if !is_valid_email(value) => Err(format!("{path}: invalid email")),
        Some("uri" | "uri-reference") if url::Url::parse(value).is_err() => {
            Err(format!("{path}: invalid URI"))
        }
        Some("date") if !looks_like_iso8601(value) || value.contains('T') => {
            Err(format!("{path}: invalid date"))
        }
        Some("date-time") if !looks_like_iso8601(value) || !value.contains('T') => {
            Err(format!("{path}: invalid date-time"))
        }
        _ => Ok(()),
    }
}

fn validate_number_instance(
    value: &serde_json::Number,
    schema: &serde_json::Map<String, Value>,
    path: &str,
) -> Result<(), String> {
    let number = value
        .as_f64()
        .ok_or_else(|| format!("{path}: number is out of range"))?;
    if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
        && number < minimum
    {
        return Err(format!("{path}: number is below minimum {minimum}"));
    }
    if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
        && number > maximum
    {
        return Err(format!("{path}: number is above maximum {maximum}"));
    }
    if let Some(minimum) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
        && number <= minimum
    {
        return Err(format!("{path}: number must be greater than {minimum}"));
    }
    if let Some(maximum) = schema.get("exclusiveMaximum").and_then(Value::as_f64)
        && number >= maximum
    {
        return Err(format!("{path}: number must be less than {maximum}"));
    }
    if let Some(multiple) = schema.get("multipleOf").and_then(Value::as_f64) {
        if multiple <= 0.0 || ((number / multiple).round() - number / multiple).abs() > 1e-9 {
            return Err(format!("{path}: number is not a multiple of {multiple}"));
        }
    }
    Ok(())
}

fn check_size(
    size: usize,
    schema: &serde_json::Map<String, Value>,
    minimum: &str,
    maximum: &str,
    path: &str,
) -> Result<(), String> {
    if let Some(limit) = schema.get(minimum).and_then(Value::as_u64)
        && size < limit as usize
    {
        return Err(format!("{path}: size is below {minimum} {limit}"));
    }
    if let Some(limit) = schema.get(maximum).and_then(Value::as_u64)
        && size > limit as usize
    {
        return Err(format!("{path}: size exceeds {maximum} {limit}"));
    }
    Ok(())
}

fn instance_matches_type(instance: &Value, declaration: &Value) -> bool {
    if let Some(ty) = declaration.as_str() {
        return instance_matches_named_type(instance, ty);
    }
    declaration.as_array().is_some_and(|types| {
        types
            .iter()
            .filter_map(Value::as_str)
            .any(|ty| instance_matches_named_type(instance, ty))
    })
}

fn instance_matches_named_type(instance: &Value, ty: &str) -> bool {
    match ty {
        "null" => instance.is_null(),
        "boolean" => instance.is_boolean(),
        "object" => instance.is_object(),
        "array" => instance.is_array(),
        "number" => instance.is_number(),
        "integer" => instance.as_i64().is_some() || instance.as_u64().is_some(),
        "string" => instance.is_string(),
        _ => false,
    }
}

fn is_json_schema_type(ty: &str) -> bool {
    matches!(
        ty,
        "null" | "boolean" | "object" | "array" | "number" | "integer" | "string"
    )
}

fn resolve_local_ref<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    if reference == "#" {
        return Some(root);
    }
    let pointer = reference.strip_prefix("#/")?;
    let mut current = root;
    for segment in pointer.split('/') {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        current = current.get(&segment)?;
    }
    Some(current)
}

fn escape_path(value: &str) -> String {
    if value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        value.to_string()
    } else {
        format!("[{value:?}]")
    }
}

/// 校验结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationResult {
    /// 解析后的值。
    pub value: Option<Value>,
    /// 是否有效。
    pub is_valid: bool,
    /// 错误文案。
    pub error: Option<String>,
}

impl ValidationResult {
    /// 构造有效结果。
    pub fn valid(value: Value) -> Self {
        Self {
            value: Some(value),
            is_valid: true,
            error: None,
        }
    }

    /// 构造错误结果。
    pub fn invalid(error: impl Into<String>) -> Self {
        Self {
            value: None,
            is_valid: false,
            error: Some(error.into()),
        }
    }
}

/// 是否看起来像 ISO 8601 date/date-time。
pub fn looks_like_iso8601(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.len() < 10 {
        return false;
    }
    let bytes = trimmed.as_bytes();
    bytes
        .get(0..4)
        .is_some_and(|year| year.iter().all(u8::is_ascii_digit))
        && bytes.get(4) == Some(&b'-')
        && bytes
            .get(5..7)
            .is_some_and(|month| month.iter().all(u8::is_ascii_digit))
        && bytes.get(7) == Some(&b'-')
        && bytes
            .get(8..10)
            .is_some_and(|day| day.iter().all(u8::is_ascii_digit))
        && matches!(bytes.get(10), None | Some(b'T'))
}

/// 判断 schema 是否是单选 enum。
pub fn is_enum_schema(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("string")
        && (schema.get("enum").is_some() || schema.get("oneOf").is_some())
}

/// 判断 schema 是否是多选 enum。
pub fn is_multi_select_enum_schema(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("array")
        && schema
            .get("items")
            .is_some_and(|items| items.get("enum").is_some() || items.get("anyOf").is_some())
}

/// 获取单选 enum 值。
pub fn get_enum_values(schema: &Value) -> Vec<String> {
    if let Some(one_of) = schema.get("oneOf").and_then(Value::as_array) {
        return one_of
            .iter()
            .filter_map(|item| item.get("const").and_then(Value::as_str))
            .map(ToString::to_string)
            .collect();
    }
    schema
        .get("enum")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect()
}

/// 获取单选 enum label。
pub fn get_enum_labels(schema: &Value) -> Vec<String> {
    if let Some(one_of) = schema.get("oneOf").and_then(Value::as_array) {
        return one_of
            .iter()
            .filter_map(|item| item.get("title").and_then(Value::as_str))
            .map(ToString::to_string)
            .collect();
    }
    if let Some(enum_names) = schema.get("enumNames").and_then(Value::as_array) {
        return enum_names
            .iter()
            .filter_map(Value::as_str)
            .map(ToString::to_string)
            .collect();
    }
    get_enum_values(schema)
}

/// 获取 enum label。
pub fn get_enum_label(schema: &Value, value: &str) -> String {
    let values = get_enum_values(schema);
    let labels = get_enum_labels(schema);
    values
        .iter()
        .position(|candidate| candidate == value)
        .and_then(|index| labels.get(index).cloned())
        .unwrap_or_else(|| value.to_string())
}

/// 获取 multi-select enum 值。
pub fn get_multi_select_values(schema: &Value) -> Vec<String> {
    let Some(items) = schema.get("items") else {
        return Vec::new();
    };
    if let Some(any_of) = items.get("anyOf").and_then(Value::as_array) {
        return any_of
            .iter()
            .filter_map(|item| item.get("const").and_then(Value::as_str))
            .map(ToString::to_string)
            .collect();
    }
    items
        .get("enum")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect()
}

/// 获取 multi-select enum labels。
pub fn get_multi_select_labels(schema: &Value) -> Vec<String> {
    let Some(items) = schema.get("items") else {
        return Vec::new();
    };
    if let Some(any_of) = items.get("anyOf").and_then(Value::as_array) {
        return any_of
            .iter()
            .filter_map(|item| item.get("title").and_then(Value::as_str))
            .map(ToString::to_string)
            .collect();
    }
    get_multi_select_values(schema)
}

/// 获取 multi-select label。
pub fn get_multi_select_label(schema: &Value, value: &str) -> String {
    let values = get_multi_select_values(schema);
    let labels = get_multi_select_labels(schema);
    values
        .iter()
        .position(|candidate| candidate == value)
        .and_then(|index| labels.get(index).cloned())
        .unwrap_or_else(|| value.to_string())
}

/// 校验 elicitation 输入。
pub fn validate_elicitation_input(string_value: &str, schema: &Value) -> ValidationResult {
    if is_enum_schema(schema) {
        let values = get_enum_values(schema);
        if values.iter().any(|value| value == string_value) {
            return ValidationResult::valid(Value::String(string_value.to_string()));
        }
        return ValidationResult::invalid(format!("Must be one of: {}", values.join(", ")));
    }

    match schema
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("string")
    {
        "string" => validate_string(string_value, schema),
        "number" => validate_number(string_value, schema, false),
        "integer" => validate_number(string_value, schema, true),
        "boolean" => validate_boolean(string_value),
        unsupported => ValidationResult::invalid(format!("Unsupported schema type: {unsupported}")),
    }
}

/// 获取格式提示。
pub fn get_format_hint(schema: &Value) -> Option<String> {
    match schema.get("type").and_then(Value::as_str)? {
        "string" => match schema.get("format").and_then(Value::as_str)? {
            "email" => Some("email address, e.g. user@example.com".to_string()),
            "uri" => Some("URI, e.g. https://example.com".to_string()),
            "date" => Some("date, e.g. 2024-03-15".to_string()),
            "date-time" => Some("date-time, e.g. 2024-03-15T14:30:00Z".to_string()),
            _ => None,
        },
        "number" | "integer" => {
            // 外部匹配仅对这两种字面类型进入此分支；
            // 保持提取的防御性，以便格式错误/非标准的 Values
            // 不能将格式化验证提示变成进程 panic。
            let ty = schema
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("number");
            let min = schema.get("minimum").and_then(Value::as_f64);
            let max = schema.get("maximum").and_then(Value::as_f64);
            match (min, max) {
                (Some(min), Some(max)) => Some(format!(
                    "({ty} between {} and {})",
                    format_number(min, ty == "integer"),
                    format_number(max, ty == "integer")
                )),
                (Some(min), None) => {
                    Some(format!("({ty} >= {})", format_number(min, ty == "integer")))
                }
                (None, Some(max)) => {
                    Some(format!("({ty} <= {})", format_number(max, ty == "integer")))
                }
                (None, None) => Some(format!(
                    "({ty}, e.g. {})",
                    if ty == "integer" { "42" } else { "3.14" }
                )),
            }
        }
        _ => None,
    }
}

/// 判断是否是 date/date-time schema。
pub fn is_date_time_schema(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("string")
        && matches!(
            schema.get("format").and_then(Value::as_str),
            Some("date" | "date-time")
        )
}

fn validate_string(string_value: &str, schema: &Value) -> ValidationResult {
    if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
        && string_value.chars().count() < min as usize
    {
        return ValidationResult::invalid(format!(
            "Must be at least {min} {}",
            plural(min, "character")
        ));
    }
    if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
        && string_value.chars().count() > max as usize
    {
        return ValidationResult::invalid(format!(
            "Must be at most {max} {}",
            plural(max, "character")
        ));
    }
    match schema.get("format").and_then(Value::as_str) {
        Some("email") if !is_valid_email(string_value) => {
            ValidationResult::invalid("Must be a valid email address, e.g. user@example.com")
        }
        Some("uri") if url::Url::parse(string_value).is_err() => {
            ValidationResult::invalid("Must be a valid URI, e.g. https://example.com")
        }
        Some("date") if !looks_like_iso8601(string_value) || string_value.trim().contains('T') => {
            ValidationResult::invalid("Must be a valid date, e.g. 2024-03-15, today, next Monday")
        }
        Some("date-time")
            if !looks_like_iso8601(string_value) || !string_value.trim().contains('T') =>
        {
            ValidationResult::invalid(
                "Must be a valid date-time, e.g. 2024-03-15T14:30:00Z, tomorrow at 3pm",
            )
        }
        _ => ValidationResult::valid(Value::String(string_value.to_string())),
    }
}

fn validate_number(string_value: &str, schema: &Value, integer: bool) -> ValidationResult {
    let label = if integer { "an integer" } else { "a number" };
    let range_msg = range_message(schema, label, integer);
    let Ok(value) = string_value.trim().parse::<f64>() else {
        return ValidationResult::invalid(range_msg);
    };
    if integer && value.fract() != 0.0 {
        return ValidationResult::invalid(range_msg);
    }
    if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
        && value < min
    {
        return ValidationResult::invalid(range_msg);
    }
    if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
        && value > max
    {
        return ValidationResult::invalid(range_msg);
    }
    if integer {
        ValidationResult::valid(Value::Number(serde_json::Number::from(value as i64)))
    } else {
        ValidationResult::valid(
            serde_json::Number::from_f64(value)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        )
    }
}

fn validate_boolean(string_value: &str) -> ValidationResult {
    match string_value.trim().to_ascii_lowercase().as_str() {
        "true" => ValidationResult::valid(Value::Bool(true)),
        "false" => ValidationResult::valid(Value::Bool(false)),
        _ => ValidationResult::invalid("Must be a boolean"),
    }
}

fn range_message(schema: &Value, type_label: &str, integer: bool) -> String {
    let min = schema.get("minimum").and_then(Value::as_f64);
    let max = schema.get("maximum").and_then(Value::as_f64);
    match (min, max) {
        (Some(min), Some(max)) => format!(
            "Must be {type_label} between {} and {}",
            format_number(min, integer),
            format_number(max, integer)
        ),
        (Some(min), None) => format!("Must be {type_label} >= {}", format_number(min, integer)),
        (None, Some(max)) => format!("Must be {type_label} <= {}", format_number(max, integer)),
        (None, None) => format!("Must be {type_label}"),
    }
}

fn format_number(value: f64, integer: bool) -> String {
    if value.fract() == 0.0 {
        if integer {
            format!("{}", value as i64)
        } else {
            format!("{}.0", value as i64)
        }
    } else {
        value.to_string()
    }
}

fn is_valid_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !domain.ends_with('.')
}

fn plural(count: u64, singular: &str) -> String {
    if count == 1 {
        singular.to_string()
    } else {
        format!("{singular}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recursive_mcp_schema_is_discoverable_and_validates_instances() {
        let schema = serde_json::json!({"type":"object","properties":{"node":{"$ref":"#/$defs/Node"}},"$defs":{"Node":{"type":"object","required":["value"],"properties":{"value":{"type":"integer"},"child":{"$ref":"#/$defs/Node"}}}}});
        assert!(validate_json_schema_document(&schema).is_ok());
        assert!(
            validate_json_schema_instance(
                &serde_json::json!({"node":{"value":1,"child":{"value":2}}}),
                &schema
            )
            .is_ok()
        );
        assert!(
            validate_json_schema_instance(
                &serde_json::json!({"node":{"value":1,"child":{"value":"bad"}}}),
                &schema
            )
            .is_err()
        );
    }

    use serde_json::json;

    #[test]
    fn detects_iso8601_shape() {
        assert!(looks_like_iso8601("2024-03-15"));
        assert!(looks_like_iso8601("2024-03-15T14:30:00Z"));
        assert!(!looks_like_iso8601("tomorrow"));
        assert!(!looks_like_iso8601("2024-03"));
    }

    #[test]
    fn handles_enum_schema_values_and_labels() {
        let schema =
            json!({"type":"string","oneOf":[{"const":"a","title":"A"},{"const":"b","title":"B"}]});
        assert!(is_enum_schema(&schema));
        assert_eq!(get_enum_values(&schema), vec!["a", "b"]);
        assert_eq!(get_enum_label(&schema, "b"), "B");
        assert!(validate_elicitation_input("a", &schema).is_valid);
        assert!(!validate_elicitation_input("c", &schema).is_valid);
    }

    #[test]
    fn handles_multi_select_schema_values_and_labels() {
        let schema = json!({"type":"array","items":{"anyOf":[{"const":"x","title":"X"},{"const":"y","title":"Y"}]}});
        assert!(is_multi_select_enum_schema(&schema));
        assert_eq!(get_multi_select_values(&schema), vec!["x", "y"]);
        assert_eq!(get_multi_select_label(&schema, "x"), "X");
    }

    #[test]
    fn validates_string_formats_and_lengths() {
        assert!(
            validate_elicitation_input(
                "user@example.com",
                &json!({"type":"string","format":"email"})
            )
            .is_valid
        );
        assert!(
            !validate_elicitation_input("bad", &json!({"type":"string","format":"email"})).is_valid
        );
        assert!(
            validate_elicitation_input(
                "https://example.com",
                &json!({"type":"string","format":"uri"})
            )
            .is_valid
        );
        assert!(!validate_elicitation_input("x", &json!({"type":"string","minLength":2})).is_valid);
    }

    #[test]
    fn validates_date_and_date_time() {
        assert!(
            validate_elicitation_input("2024-03-15", &json!({"type":"string","format":"date"}))
                .is_valid
        );
        assert!(
            !validate_elicitation_input("tomorrow", &json!({"type":"string","format":"date"}))
                .is_valid
        );
        assert!(
            validate_elicitation_input(
                "2024-03-15T14:30:00Z",
                &json!({"type":"string","format":"date-time"})
            )
            .is_valid
        );
    }

    #[test]
    fn validates_number_integer_and_boolean() {
        assert_eq!(
            validate_elicitation_input("3.5", &json!({"type":"number","minimum":1,"maximum":4}))
                .value,
            Some(json!(3.5))
        );
        assert!(!validate_elicitation_input("3.5", &json!({"type":"integer"})).is_valid);
        assert_eq!(
            validate_elicitation_input("true", &json!({"type":"boolean"})).value,
            Some(json!(true))
        );
    }

    #[test]
    fn format_hints_match_ts_text() {
        assert_eq!(
            get_format_hint(&json!({"type":"string","format":"email"})).unwrap(),
            "email address, e.g. user@example.com"
        );
        assert_eq!(
            get_format_hint(&json!({"type":"integer","minimum":1,"maximum":3})).unwrap(),
            "(integer between 1 and 3)"
        );
    }
}
