use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaViolation {
    pub instance_path: String,
    pub schema_path: String,
    pub reason: String,
}

impl SchemaViolation {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-protocol schema 子范围 0xP001C001。
    pub fn error_code(&self) -> &'static str {
        "0xP001C001"
    }
}

impl std::fmt::Display for SchemaViolation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "[{}] schema violation at {} against {}: {}",
            self.error_code(),
            self.instance_path,
            self.schema_path,
            self.reason
        )
    }
}

pub fn validate_json_schema(value: &Value, schema: &Value) -> Result<(), Vec<SchemaViolation>> {
    let mut violations = Vec::new();
    validate(value, schema, "$", "$", &mut violations);
    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

fn validate(
    value: &Value,
    schema: &Value,
    instance_path: &str,
    schema_path: &str,
    violations: &mut Vec<SchemaViolation>,
) {
    let Some(object) = schema.as_object() else {
        violations.push(violation(
            instance_path,
            schema_path,
            "schema must be an object",
        ));
        return;
    };

    if let Some(expected) = object.get("const")
        && value != expected
    {
        violations.push(violation(
            instance_path,
            schema_path,
            "value does not equal const",
        ));
    }
    if let Some(values) = object.get("enum").and_then(Value::as_array)
        && !values.iter().any(|candidate| candidate == value)
    {
        violations.push(violation(
            instance_path,
            schema_path,
            "value is not in enum",
        ));
    }

    if let Some(types) = object.get("type")
        && !matches_type(value, types)
    {
        violations.push(violation(
            instance_path,
            &format!("{schema_path}.type"),
            format!("expected {}, got {}", render_type(types), json_type(value)),
        ));
        return;
    }

    if let Some(all_of) = object.get("allOf").and_then(Value::as_array) {
        for (index, branch) in all_of.iter().enumerate() {
            validate(
                value,
                branch,
                instance_path,
                &format!("{schema_path}.allOf[{index}]"),
                violations,
            );
        }
    }
    if let Some(any_of) = object.get("anyOf").and_then(Value::as_array)
        && !any_of
            .iter()
            .any(|branch| validate_json_schema(value, branch).is_ok())
    {
        violations.push(violation(
            instance_path,
            schema_path,
            "no anyOf branch matched",
        ));
    }
    if let Some(one_of) = object.get("oneOf").and_then(Value::as_array) {
        let matches = one_of
            .iter()
            .filter(|branch| validate_json_schema(value, branch).is_ok())
            .count();
        if matches != 1 {
            violations.push(violation(
                instance_path,
                schema_path,
                format!("expected exactly one oneOf branch, matched {matches}"),
            ));
        }
    }

    match value {
        Value::Object(instance) => {
            validate_object(instance, object, instance_path, schema_path, violations)
        }
        Value::Array(instance) => {
            validate_array(instance, object, instance_path, schema_path, violations)
        }
        Value::String(instance) => {
            validate_string(instance, object, instance_path, schema_path, violations)
        }
        Value::Number(instance) => {
            validate_number(instance, object, instance_path, schema_path, violations)
        }
        _ => {}
    }
}

fn validate_object(
    instance: &serde_json::Map<String, Value>,
    schema: &serde_json::Map<String, Value>,
    instance_path: &str,
    schema_path: &str,
    violations: &mut Vec<SchemaViolation>,
) {
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !instance.contains_key(key) {
                violations.push(violation(
                    instance_path,
                    &format!("{schema_path}.required"),
                    format!("missing required property '{key}'"),
                ));
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, child_schema) in properties {
            if let Some(child) = instance.get(key) {
                validate(
                    child,
                    child_schema,
                    &format!("{instance_path}.{key}"),
                    &format!("{schema_path}.properties.{key}"),
                    violations,
                );
            }
        }
    }
    // An omitted properties map defines no named properties, rather than
    // disabling additionalProperties validation.
    let properties = schema.get("properties").and_then(Value::as_object);
    if matches!(schema.get("additionalProperties"), Some(Value::Bool(false))) {
        for key in instance.keys() {
            if properties.is_none_or(|properties| !properties.contains_key(key)) {
                violations.push(violation(
                    &format!("{instance_path}.{key}"),
                    &format!("{schema_path}.additionalProperties"),
                    "additional property is forbidden",
                ));
            }
        }
    }
    bounds(
        instance.len() as f64,
        schema,
        "minProperties",
        "maxProperties",
        instance_path,
        schema_path,
        violations,
    );
}

fn validate_array(
    instance: &[Value],
    schema: &serde_json::Map<String, Value>,
    instance_path: &str,
    schema_path: &str,
    violations: &mut Vec<SchemaViolation>,
) {
    bounds(
        instance.len() as f64,
        schema,
        "minItems",
        "maxItems",
        instance_path,
        schema_path,
        violations,
    );
    if let Some(items) = schema.get("items") {
        for (index, item) in instance.iter().enumerate() {
            validate(
                item,
                items,
                &format!("{instance_path}[{index}]"),
                &format!("{schema_path}.items"),
                violations,
            );
        }
    }
}

fn validate_string(
    instance: &str,
    schema: &serde_json::Map<String, Value>,
    instance_path: &str,
    schema_path: &str,
    violations: &mut Vec<SchemaViolation>,
) {
    bounds(
        instance.chars().count() as f64,
        schema,
        "minLength",
        "maxLength",
        instance_path,
        schema_path,
        violations,
    );
}

fn validate_number(
    instance: &serde_json::Number,
    schema: &serde_json::Map<String, Value>,
    instance_path: &str,
    schema_path: &str,
    violations: &mut Vec<SchemaViolation>,
) {
    let value = instance.as_f64().unwrap_or_default();
    bounds(
        value,
        schema,
        "minimum",
        "maximum",
        instance_path,
        schema_path,
        violations,
    );
}

fn bounds(
    value: f64,
    schema: &serde_json::Map<String, Value>,
    minimum: &str,
    maximum: &str,
    instance_path: &str,
    schema_path: &str,
    violations: &mut Vec<SchemaViolation>,
) {
    if let Some(minimum_value) = schema.get(minimum).and_then(Value::as_f64)
        && value < minimum_value
    {
        violations.push(violation(
            instance_path,
            &format!("{schema_path}.{minimum}"),
            format!("value {value} is below {minimum_value}"),
        ));
    }
    if let Some(maximum_value) = schema.get(maximum).and_then(Value::as_f64)
        && value > maximum_value
    {
        violations.push(violation(
            instance_path,
            &format!("{schema_path}.{maximum}"),
            format!("value {value} exceeds {maximum_value}"),
        ));
    }
}

fn matches_type(value: &Value, expected: &Value) -> bool {
    match expected {
        Value::String(kind) => matches_type_name(value, kind),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .any(|kind| matches_type_name(value, kind)),
        _ => false,
    }
}

fn matches_type_name(value: &Value, expected: &str) -> bool {
    match expected {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        _ => false,
    }
}

fn render_type(value: &Value) -> String {
    match value {
        Value::String(kind) => kind.clone(),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("|"),
        _ => "invalid type declaration".to_string(),
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.as_i64().is_some() || number.as_u64().is_some() => {
            "integer"
        }
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn violation(instance_path: &str, schema_path: &str, reason: impl Into<String>) -> SchemaViolation {
    SchemaViolation {
        instance_path: instance_path.to_string(),
        schema_path: schema_path.to_string(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn additional_properties_are_rejected_without_a_properties_map() {
        for schema in [
            json!({"type":"object","additionalProperties":false}),
            json!({"type":"object","properties":{},"additionalProperties":false}),
        ] {
            assert!(validate_json_schema(&json!({}), &schema).is_ok());
            let errors = validate_json_schema(&json!({"extra":true}), &schema).unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].instance_path, "$.extra");
            assert_eq!(errors[0].schema_path, "$.additionalProperties");
        }
        assert!(validate_json_schema(&json!({"extra":true}), &json!({"type":"object"})).is_ok());
        let nested = json!({"type":"object","properties":{"params":{
            "type":"object","additionalProperties":false
        }}});
        assert!(validate_json_schema(&json!({"params":{"extra":true}}), &nested).is_err());
    }

    #[test]
    fn validates_nested_tool_like_schema() {
        let schema = json!({
            "type": "object",
            "required": ["path", "lines"],
            "additionalProperties": false,
            "properties": {
                "path": {"type": "string", "minLength": 1},
                "lines": {"type": "array", "minItems": 1, "items": {"type": "integer", "minimum": 1}}
            }
        });
        assert!(validate_json_schema(&json!({"path":"src/lib.rs","lines":[1,2]}), &schema).is_ok());
        let errors = validate_json_schema(&json!({"path":"","lines":[0],"extra":true}), &schema)
            .unwrap_err();
        assert!(errors.len() >= 3);
    }

    #[test]
    fn any_of_and_one_of_are_checked() {
        assert!(
            validate_json_schema(
                &json!("ok"),
                &json!({"anyOf":[{"type":"string"},{"type":"integer"}]})
            )
            .is_ok()
        );
        assert!(
            validate_json_schema(
                &json!(1),
                &json!({"oneOf":[{"type":"integer"},{"type":"number"}]})
            )
            .is_err()
        );
    }
}
