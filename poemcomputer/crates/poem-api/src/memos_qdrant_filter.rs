//! Checked native filter compilation. Scalar equality preserves MemOS's
//! Qdrant contract; boolean/range/membership conditions extend the shared runtime.
use serde_json::{Map, Value, json};
pub(super) fn compile(filter: &Map<String, Value>) -> Result<Value, String> {
    let result = condition(&Value::Object(filter.clone()), 0, true)?;
    if serde_json::to_vec(&result)
        .map_err(|_| "invalid Qdrant filter")?
        .len()
        > 65536
    {
        return Err("Qdrant filter exceeds limit".into());
    }
    Ok(result)
}
fn scalar(value: &Value) -> Result<(), String> {
    if value.is_string() || value.is_boolean() || value.as_i64().is_some() {
        Ok(())
    } else {
        Err("Qdrant exact match requires string, boolean or signed integer".into())
    }
}
fn equal(field: &str, value: &Value) -> Result<Value, String> {
    scalar(value)?;
    Ok(json!({"key":field,"match":{"value":value}}))
}
fn condition(value: &Value, depth: usize, root: bool) -> Result<Value, String> {
    if depth > 16 {
        return Err("Qdrant filter nesting exceeds limit".into());
    }
    let map = value.as_object().ok_or("Qdrant filter must be object")?;
    if map.len() > 1024 || (!root && map.is_empty()) {
        return Err("invalid Qdrant filter condition size".into());
    }
    let mut must = Vec::new();
    for (field, value) in map {
        match field.as_str() {
            "and" | "or" => {
                let values = value
                    .as_array()
                    .ok_or("Qdrant logical filter requires array")?;
                if values.is_empty() || values.len() > 1024 {
                    return Err("invalid Qdrant logical filter size".into());
                }
                let children = values
                    .iter()
                    .map(|child| condition(child, depth + 1, false))
                    .collect::<Result<Vec<_>, _>>()?;
                must.push(if field == "and" {
                    json!({"must":children})
                } else {
                    json!({"should":children})
                });
            }
            "not" => must.push(json!({"must_not":[condition(value,depth+1,false)?]})),
            _ => {
                if field.is_empty() || field.len() > 1024 {
                    return Err("invalid Qdrant payload field".into());
                }
                if let Some(operators) = value.as_object() {
                    if operators.is_empty() || operators.len() > 32 {
                        return Err("invalid Qdrant operator count".into());
                    }
                    let mut range = Map::new();
                    let mut seen = std::collections::HashSet::new();
                    for (operator, operand) in operators {
                        if !seen.insert(operator.to_ascii_lowercase()) {
                            return Err("duplicate Qdrant filter operator".into());
                        }
                        match operator.to_ascii_lowercase().as_str() {
                            "eq" | "contains" => must.push(equal(field, operand)?),
                            "ne" | "icontains" => {
                                must.push(json!({"must_not":[equal(field,operand)?]}))
                            }
                            "in" => {
                                let values =
                                    operand.as_array().ok_or("Qdrant in requires array")?;
                                if values.is_empty() || values.len() > 1024 {
                                    return Err("invalid Qdrant membership list size".into());
                                }
                                if !(values.iter().all(Value::is_string)
                                    || values.iter().all(|v| v.as_i64().is_some()))
                                {
                                    return Err("Qdrant membership requires homogeneous strings or integers".into());
                                }
                                must.push(json!({"key":field,"match":{"any":values}}));
                            }
                            "gt" | "gte" | "lt" | "lte" => {
                                if !operand.as_f64().is_some_and(f64::is_finite) {
                                    return Err(
                                        "Qdrant numeric range requires a finite number".into()
                                    );
                                }
                                range.insert(operator.to_ascii_lowercase(), operand.clone());
                            }
                            _ => return Err("unsupported Qdrant filter operator".into()),
                        }
                    }
                    if !range.is_empty() {
                        must.push(json!({"key":field,"range":range}));
                    }
                } else {
                    must.push(equal(field, value)?);
                }
            }
        }
    }
    Ok(json!({"must":must}))
}
