//! PolarDB upstream filter expressions compiled to bound JSON parameters.
use serde_json::{Value, json};

const ROOT_FIELDS: &[&str] = &[
    "id",
    "key",
    "tags",
    "type",
    "usage",
    "memory",
    "status",
    "sources",
    "user_id",
    "graph_id",
    "user_name",
    "background",
    "confidence",
    "created_at",
    "session_id",
    "updated_at",
    "memory_type",
    "node_type",
    "info",
    "source",
    "file_ids",
    "project_id",
    "manager_user_id",
    "delete_time",
    "related_id",
];

struct Compiler {
    base: usize,
    values: Vec<Value>,
    nodes: usize,
}
impl Compiler {
    fn bind(&mut self, value: Value) -> String {
        self.values.push(value);
        format!("${}::jsonb", self.base + self.values.len())
    }
    fn expression(&mut self, filter: &Value, depth: usize) -> Result<String, String> {
        self.nodes += 1;
        if depth > 16 || self.nodes > 512 {
            return Err("PolarDB filter complexity exceeded".into());
        }
        let object = filter
            .as_object()
            .filter(|v| v.len() <= 128)
            .ok_or("PolarDB filter requires bounded object")?;
        let mut parts = Vec::new();
        for (field, value) in object {
            if field == "and" || field == "or" {
                let children = value
                    .as_array()
                    .filter(|v| v.len() <= 128)
                    .ok_or("PolarDB logical filter requires bounded array")?;
                let clauses = children
                    .iter()
                    .map(|v| self.expression(v, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                parts.push(if clauses.is_empty() {
                    if field == "and" { "TRUE" } else { "FALSE" }.into()
                } else {
                    format!(
                        "({})",
                        clauses.join(if field == "and" { " AND " } else { " OR " })
                    )
                });
                continue;
            }
            if field.is_empty() || field.len() > 256 || field.contains('\0') {
                return Err("invalid PolarDB filter field".into());
            }
            let (path, raw) = if let Some(raw) = field.strip_prefix("info.") {
                if raw.is_empty() {
                    return Err("empty PolarDB info field".into());
                }
                (json!(["info", raw]), raw)
            } else if ROOT_FIELDS.contains(&field.as_str()) {
                (json!([field]), field.as_str())
            } else {
                (json!(["info", field]), field.as_str())
            };
            let path = self.bind(path);
            let property = format!("(p #> ARRAY(SELECT jsonb_array_elements_text({path})))");
            if let Some(ops) = value.as_object() {
                if ops.is_empty() {
                    return Err("empty PolarDB filter comparison".into());
                }
                for (op, operand) in ops {
                    parts.push(self.comparison(&property, raw, op, operand)?);
                }
            } else {
                let operand = self.bind(value.clone());
                parts.push(format!("{property} = {operand}"));
            }
        }
        Ok(if parts.is_empty() {
            "TRUE".into()
        } else {
            format!("({})", parts.join(" AND "))
        })
    }
    fn comparison(
        &mut self,
        property: &str,
        field: &str,
        op: &str,
        value: &Value,
    ) -> Result<String, String> {
        let array = matches!(field, "tags" | "sources" | "file_ids");
        match op {
            "=" => {
                let value = if matches!(field, "tags" | "sources") && !value.is_array() {
                    json!([value])
                } else {
                    value.clone()
                };
                let parameter = self.bind(value);
                Ok(format!("{property} = {parameter}"))
            }
            "contains" => {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                let parameter = self.bind(json!([text]));
                Ok(format!("{property} @> {parameter}"))
            }
            "in" => {
                let values = value
                    .as_array()
                    .filter(|v| v.len() <= 10000)
                    .ok_or("PolarDB in requires bounded array")?;
                let parameter = self.bind(json!(values));
                Ok(if array {
                    format!(
                        "EXISTS (SELECT 1 FROM jsonb_array_elements({parameter}) candidate WHERE {property} @> jsonb_build_array(candidate #>> '{{}}'))"
                    )
                } else {
                    format!(
                        "EXISTS (SELECT 1 FROM jsonb_array_elements({parameter}) candidate WHERE {property}=candidate)"
                    )
                })
            }
            "like" | "nolike" => {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                let parameter = self.bind(json!(text));
                Ok(format!(
                    "strpos(({property} #>> '{{}}'),({parameter} #>> '{{}}')) {} 0",
                    if op == "like" { ">" } else { "=" }
                ))
            }
            "gt" | "gte" | "lt" | "lte" => {
                if !value.is_number() && !value.is_string() {
                    return Err("invalid PolarDB range operand".into());
                }
                let operator = match op {
                    "gt" => ">",
                    "gte" => ">=",
                    "lt" => "<",
                    _ => "<=",
                };
                let parameter = self.bind(value.clone());
                if field.ends_with("_at") && value.is_string() {
                    Ok(format!(
                        "({property} #>> '{{}}')::timestamp {operator} ({parameter} #>> '{{}}')::timestamp"
                    ))
                } else {
                    Ok(format!(
                        "(jsonb_typeof({property})=jsonb_typeof({parameter}) AND {property} {operator} {parameter})"
                    ))
                }
            }
            _ => Err("unsupported PolarDB filter operator".into()),
        }
    }
}

/// `base` is the number of parameters already bound by the enclosing query.
pub(crate) fn compile(filter: Option<&Value>, base: usize) -> Result<(String, Vec<Value>), String> {
    let mut compiler = Compiler {
        base,
        values: Vec::new(),
        nodes: 0,
    };
    let sql = match filter {
        None | Some(Value::Null) => "TRUE".into(),
        Some(value) => compiler.expression(value, 0)?,
    };
    if compiler.values.len() > 10000 {
        return Err("PolarDB filter parameter limit exceeded".into());
    }
    Ok((sql, compiler.values))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binds_paths_values_and_preserves_upstream_operators() {
        let hostile = "x'); DROP TABLE Memory; --";
        let (sql, values) = compile(
            Some(&json!({"and":[
                {"or":[{"tags":{"in":[hostile,"a"]}},{"custom":{"contains":hostile}}]},
                {"created_at":{"gte":"2026-01-01"}}, {"info.project":{"nolike":"%_"}},
                {"tags":{"=":"only"}}
            ]})),
            5,
        )
        .unwrap();
        assert!(!sql.contains(hostile));
        assert!(!sql.contains("project"));
        assert!(sql.contains("$6::jsonb"));
        assert!(sql.contains(" OR ") && sql.contains(" AND ") && sql.contains("::timestamp"));
        assert!(values.contains(&json!(["info", "custom"])));
        assert!(values.contains(&json!(["only"])));
        assert!(values.contains(&json!("%_")));
    }
    #[test]
    fn rejects_invalid_filters_and_bounds_recursion() {
        for value in [
            json!([]),
            json!({"and":{}}),
            json!({"tags":{"in":"x"}}),
            json!({"x":{"unknown":1}}),
            json!({"x":{}}),
            json!({"info.":1}),
        ] {
            assert!(compile(Some(&value), 0).is_err(), "{value}");
        }
        let mut deep = json!({"id":"a"});
        for _ in 0..18 {
            deep = json!({"and":[deep]});
        }
        assert!(compile(Some(&deep), 0).is_err());
        assert_eq!(compile(Some(&json!({"or":[]})), 0).unwrap().0, "(FALSE)");
        assert_eq!(compile(None, 0).unwrap(), ("TRUE".into(), vec![]));
    }
}
