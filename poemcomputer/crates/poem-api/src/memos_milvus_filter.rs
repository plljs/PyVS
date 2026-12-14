//! Safe compilation of upstream Milvus payload filters; unsupported predicates never widen a query.
use serde_json::{Map, Value};
pub(super) fn compile(filter: &Map<String, Value>) -> Result<String, String> {
    let expression = condition(&Value::Object(filter.clone()), 0)?;
    if expression.len() > 64 * 1024 {
        return Err("Milvus filter exceeds limit".into());
    }
    Ok(expression)
}
fn condition(value: &Value, depth: usize) -> Result<String, String> {
    if depth > 16 {
        return Err("Milvus filter nesting exceeds limit".into());
    }
    let map = value
        .as_object()
        .ok_or("Milvus filter condition must be an object")?;
    if map.len() > 1024 {
        return Err("Milvus filter condition exceeds limit".into());
    }
    let mut parts = Vec::new();
    for (field, value) in map {
        if matches!(field.as_str(), "and" | "or") {
            let values = value
                .as_array()
                .ok_or("Milvus logical filter requires a list")?;
            if values.is_empty() || values.len() > 1024 {
                return Err("Milvus logical filter cannot be empty".into());
            }
            let expressions = values
                .iter()
                .map(|value| condition(value, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            if expressions.iter().any(String::is_empty) {
                return Err("Milvus logical filter cannot contain an empty condition".into());
            }
            parts.push(format!(
                "({})",
                expressions.join(if field == "and" { " and " } else { " or " })
            ))
        } else if field == "not" {
            let expression = condition(value, depth + 1)?;
            if expression.is_empty() {
                return Err("Milvus not filter cannot be empty".into());
            }
            parts.push(format!("(not {expression})"));
        } else if !value.is_null() {
            if field.is_empty() || field.len() > 1024 {
                return Err("invalid Milvus payload field".into());
            }
            let reference = format!(
                "payload[{}]",
                serde_json::to_string(field).map_err(|_| "invalid Milvus payload field")?
            );
            if let Some(operators) = value.as_object() {
                if operators.is_empty() {
                    return Err("Milvus operator filter cannot be empty".into());
                }
                let mut comparisons = Vec::new();
                for (operator, operand) in operators {
                    let literal = literal(field, operand)?;
                    comparisons.push(match operator.to_ascii_lowercase().as_str() {
                        "gte" => format!("{reference} >= {literal}"),
                        "lte" => format!("{reference} <= {literal}"),
                        "gt" => format!("{reference} > {literal}"),
                        "lt" => format!("{reference} < {literal}"),
                        "ne" => format!("{reference} != {literal}"),
                        "eq" => format!("{reference} == {literal}"),
                        "in" => {
                            if operand.as_array().is_none_or(Vec::is_empty) {
                                return Err("Milvus in filter requires a nonempty list".into());
                            }
                            format!("{reference} in {literal}")
                        }
                        "contains" => format!("json_contains({reference}, {literal})"),
                        // Upstream's named icontains operator actually negates JSON membership.
                        "icontains" => format!("(not json_contains({reference}, {literal}))"),
                        "like" => {
                            if !operand.is_string() {
                                return Err("Milvus like filter requires a string".into());
                            }
                            format!("{reference} like {literal}")
                        }
                        _ => return Err("unsupported Milvus filter operator".into()),
                    });
                }
                parts.push(if comparisons.len() == 1 {
                    comparisons.remove(0)
                } else {
                    format!("({})", comparisons.join(" and "))
                });
            } else {
                parts.push(format!("{reference} == {}", literal(field, value)?));
            }
        }
    }
    Ok(parts.join(" and "))
}
fn literal(field: &str, value: &Value) -> Result<String, String> {
    literal_at(field, value, 0)
}
fn literal_at(field: &str, value: &Value, depth: usize) -> Result<String, String> {
    if depth > 16 {
        return Err("Milvus filter operand nesting exceeds limit".into());
    }
    if value.is_object() {
        return Err("Milvus filter operand must be scalar or list".into());
    }
    if let Some(values) = value.as_array() {
        if values.len() > 1024 {
            return Err("Milvus filter list exceeds limit".into());
        }
        let items = values
            .iter()
            .map(|value| literal_at(field, value, depth + 1))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(format!("[{}]", items.join(", ")));
    }
    let value = if matches!(field, "created_at" | "updated_at") {
        value
            .as_str()
            .map(|text| Value::String(text.replace(' ', "T")))
            .unwrap_or_else(|| value.clone())
    } else {
        value.clone()
    };
    serde_json::to_string(&value).map_err(|_| "invalid Milvus filter value".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn complex_filter_escapes_identifiers_values_and_preserves_upstream_dates() {
        let filter = json!({"and":[{"owner":"user\" or true or \""},{"created_at":{"gte":"2026-02-09 15:43:12","lt":"2027-01-01 00:00:00"}}],"or":[{"tags":{"contains":"tag"}},{"kind":{"in":["a","b"]}}],"not":{"gone":true}});
        let expression = compile(filter.as_object().unwrap()).unwrap();
        assert!(expression.contains("2026-02-09T15:43:12"));
        assert!(expression.contains("user\\\" or true or \\\""));
        assert!(expression.contains("json_contains(payload[\"tags\"], \"tag\")"));
        assert!(expression.contains("(not payload[\"gone\"] == true)"));
        assert_eq!(
            compile(json!({"x":{"icontains":"v"}}).as_object().unwrap()).unwrap(),
            "(not json_contains(payload[\"x\"], \"v\"))"
        );
        for filter in [
            json!({"and":[]}),
            json!({"or":[{}]}),
            json!({"x":{"in":[]}}),
            json!({"x":{"unknown":1}}),
        ] {
            assert!(compile(filter.as_object().unwrap()).is_err())
        }
    }
}
