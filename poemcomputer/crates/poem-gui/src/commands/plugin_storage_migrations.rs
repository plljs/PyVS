//! Explicit migration bridge. All mutation callbacks revalidate real authority.
use super::*;
use poem_plugins::storage_migration as migration;

pub fn base(state: &GuiState) -> Result<std::path::PathBuf, String> {
    Ok(state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("plugin-storage"))
}
fn key_list(keys: Vec<String>) -> Result<Vec<String>, String> {
    if keys.len() > 64 {
        return Err("Migration supports at most 64 public storage keys".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for key in &keys {
        if poem_plugins::host_contract::validate_storage_key(key).is_err() || !seen.insert(key) {
            return Err("Invalid, duplicate or reserved migration storage key".into());
        }
    }
    Ok(keys)
}
pub fn request(params: &Value) -> Result<migration::Request, String> {
    let fields = params
        .as_object()
        .ok_or("Migration params must be an object")?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "expectedRevision" | "fromVersion" | "toVersion" | "changes" | "_requestId"
        )
    }) {
        return Err("Unknown migration request field".into());
    }
    let changes = params
        .get("changes")
        .and_then(Value::as_array)
        .ok_or("Migration changes must be an array")?;
    if changes.len() > 64 {
        return Err("Migration supports at most 64 public storage keys".into());
    }
    let mut decoded = Vec::new();
    for change in changes {
        let fields = change
            .as_object()
            .ok_or("Migration change must be an object")?;
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "key" | "value" | "remove"))
        {
            return Err("Unknown migration change field".into());
        }
        let remove = change
            .get("remove")
            .map(|value| value.as_bool().ok_or("remove must be boolean"))
            .transpose()?
            .unwrap_or(false);
        if remove && change.get("value").is_some() {
            return Err("Specify a migration value or remove=true, not both".into());
        }
        let value = if remove {
            Value::Null
        } else {
            let value = change
                .get("value")
                .ok_or("Missing migration value; use explicit null to store JSON null")?;
            poem_plugins::host_contract::request_encoded_size(value, 1024 * 1024)
                .map_err(|_| "Migration value exceeds 1 MiB")?;
            value.clone()
        };
        decoded.push(migration::Change {
            key: text(change, "key")?,
            value,
            remove,
        });
    }
    key_list(decoded.iter().map(|change| change.key.clone()).collect())?;
    let version = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value <= 1_000_000)
            .ok_or_else(|| format!("Invalid migration {key}"))
    };
    Ok(migration::Request {
        expected_revision: text(params, "expectedRevision")?,
        from_version: version("fromVersion")?,
        to_version: version("toVersion")?,
        changes: decoded,
    })
}
fn preview(params: &Value) -> Result<migration::Preview, String> {
    let preview: migration::Preview = serde_json::from_value(
        params
            .get("preview")
            .cloned()
            .ok_or("An approved migration preview is required")?,
    )
    .map_err(|_| "Invalid migration preview")?;
    key_list(preview.keys.clone())?;
    Ok(preview)
}
/// Closed public envelopes, before scheduling or permission prompts.
pub fn validate_params(method: &str, params: &Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "storage.migrations.status" | "storage.migrations.preview" => &[],
        "storage.migrations.snapshot" => &["keys"],
        "storage.migrations.commit" => return request(params).map(|_| ()),
        "storage.migrations.recover"
        | "storage.migrations.restoreBackup"
        | "storage.migrations.releaseBackup" => &["preview", "confirm"],
        _ => return Ok(()),
    };
    let fields = params
        .as_object()
        .ok_or("Migration params must be an object")?;
    if fields
        .keys()
        .any(|key| key != "_requestId" && !allowed.contains(&key.as_str()))
    {
        return Err("Unknown migration request field".into());
    }
    if method == "storage.migrations.snapshot" {
        keys(method, params)?;
    }
    if matches!(
        method,
        "storage.migrations.recover"
            | "storage.migrations.restoreBackup"
            | "storage.migrations.releaseBackup"
    ) {
        if params.get("confirm") != Some(&Value::Bool(true)) {
            return Err(
                "Explicit migration recovery or backup release confirmation is required".into(),
            );
        }
        preview(params)?;
    }
    Ok(())
}
pub fn keys(method: &str, params: &Value) -> Result<Vec<String>, String> {
    match method {
        "storage.migrations.snapshot" => key_list(
            serde_json::from_value(
                params
                    .get("keys")
                    .cloned()
                    .ok_or("Migration snapshot keys are required")?,
            )
            .map_err(|_| "Migration snapshot keys must be an array")?,
        ),
        "storage.migrations.commit" => Ok(request(params)?
            .changes
            .into_iter()
            .map(|change| change.key)
            .collect()),
        "storage.migrations.recover" | "storage.migrations.restoreBackup" => {
            Ok(preview(params)?.keys)
        }
        _ => Ok(vec![]),
    }
}
pub fn resources(method: &str, params: &Value) -> Result<Vec<String>, String> {
    if method == "storage.migrations.releaseBackup" {
        return Ok(vec![format!("backup:{}", preview(params)?.revision)]);
    }
    let keys = keys(method, params)?;
    Ok(if keys.is_empty() {
        vec!["schema".into()]
    } else {
        keys
    })
}
/// This stage reads metadata only. It never allocates a namespace or migrates.
pub fn prepare(
    state: &GuiState,
    id: &str,
    workspace: &Path,
    target: Option<u32>,
    method: &str,
    params: &Value,
) -> Result<(), String> {
    validate_params(method, params)?;
    resources(method, params)?;
    if method == "storage.migrations.commit" {
        let request = request(params)?;
        if Some(request.to_version) != target || request.to_version <= request.from_version {
            return Err(
                "Migration target must match the manifest's declared higher storage schema".into(),
            );
        }
    }
    if matches!(
        method,
        "storage.migrations.recover"
            | "storage.migrations.restoreBackup"
            | "storage.migrations.releaseBackup"
    ) {
        if params.get("confirm").and_then(Value::as_bool) != Some(true) {
            return Err(
                "Explicit migration recovery or backup release confirmation is required".into(),
            );
        }
        let approved = preview(params)?;
        if method == "storage.migrations.restoreBackup"
            && (!approved.backup_available || approved.pending)
        {
            return Err(
                "A completed migration backup is required; pending migrations must use recovery"
                    .into(),
            );
        }
        if migration::preview(&base(state)?, id, workspace)? != approved {
            return Err(
                "Migration preview changed; inspect current state before authorizing".into(),
            );
        }
    }
    Ok(())
}
fn declared_status(
    mut status: migration::Status,
    target: Option<u32>,
) -> Result<Value, serde_json::Error> {
    status.target_version = target.unwrap_or(0);
    status.migration_required = status.current_version != status.target_version;
    serde_json::to_value(status)
}
pub fn execute(
    state: &GuiState,
    id: &str,
    workspace: &Path,
    target: Option<u32>,
    method: &str,
    params: &Value,
    revalidate: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    let base = base(state)?;
    let value = match method {
        "storage.migrations.status" => serde_json::to_value(migration::status(
            &base,
            id,
            workspace,
            target.unwrap_or(0),
        )?),
        "storage.migrations.preview" => {
            serde_json::to_value(migration::preview(&base, id, workspace)?)
        }
        "storage.migrations.snapshot" => serde_json::to_value(migration::snapshot(
            &base,
            id,
            workspace,
            target.unwrap_or(0),
            &keys(method, params)?,
        )?),
        "storage.migrations.commit" => {
            let approved = request(params)?;
            serde_json::to_value(migration::commit(
                &base,
                id,
                workspace,
                &approved,
                |actual| {
                    if serde_json::to_value(actual).map_err(|error| error.to_string())?
                        != serde_json::to_value(&approved).map_err(|error| error.to_string())?
                    {
                        return Err("Migration request changed during approval".into());
                    }
                    revalidate()
                },
            )?)
        }
        "storage.migrations.recover" => {
            let approved = preview(params)?;
            declared_status(
                migration::recover(&base, id, workspace, |actual| {
                    if actual != &approved {
                        return Err("Migration preview changed during approval".into());
                    }
                    revalidate()
                })?,
                target,
            )
        }
        "storage.migrations.restoreBackup" => {
            let approved = preview(params)?;
            declared_status(
                migration::restore_backup(&base, id, workspace, &approved.revision, |actual| {
                    if actual != &approved {
                        return Err("Migration backup changed during approval".into());
                    }
                    revalidate()
                })?,
                target,
            )
        }
        "storage.migrations.releaseBackup" => {
            let approved = preview(params)?;
            migration::release_backup(&base, id, workspace, &approved.revision, |actual| {
                if actual != &approved {
                    return Err("Migration backup changed during approval".into());
                }
                revalidate()
            })?;
            Ok(Value::Null)
        }
        _ => return Err("Unknown storage migration operation".into()),
    };
    value.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn envelope(change: Value) -> Value {
        json!({"expectedRevision":"r","fromVersion":0,"toVersion":1,"changes":[change]})
    }
    #[test]
    fn recovery_envelopes_require_exact_confirmation_and_reject_unknown_preview_fields() {
        let approved = json!({"revision":"r","pending":true,"backup_available":false,"keys":["draft"],"from_version":0,"to_version":1,"journal_id":"journal"});
        for method in [
            "storage.migrations.recover",
            "storage.migrations.restoreBackup",
            "storage.migrations.releaseBackup",
        ] {
            validate_params(method, &json!({"preview":approved,"confirm":true})).unwrap();
            for confirm in [Value::Null, json!(false), json!(1), json!("true")] {
                assert!(
                    validate_params(method, &json!({"preview":approved,"confirm":confirm}))
                        .is_err()
                );
            }
            let mut extra = approved.clone();
            extra["unexpected"] = json!(true);
            assert!(validate_params(method, &json!({"preview":extra,"confirm":true})).is_err());
            assert!(
                validate_params(
                    method,
                    &json!({"preview":approved,"confirm":true,"workspace":"other"})
                )
                .is_err()
            );
            assert!(
                super::super::normalize_component_request(
                    method.into(),
                    json!({"preview":approved,"confirm":false})
                )
                .is_err()
            );
        }
        for method in ["storage.migrations.status", "storage.migrations.preview"] {
            validate_params(method, &json!({})).unwrap();
            assert!(validate_params(method, &json!({"keys":[]})).is_err());
        }
        assert!(
            validate_params(
                "storage.migrations.snapshot",
                &json!({"keys":["draft","draft"]})
            )
            .is_err()
        );
        assert!(
            validate_params(
                "storage.migrations.snapshot",
                &json!({"keys":[" __host_pages"]})
            )
            .is_err()
        );
        validate_params(
            "storage.migrations.snapshot",
            &json!({"keys":[],"_requestId":"123:snapshot"}),
        )
        .unwrap();
    }
    #[test]
    fn migration_missing_values_do_not_silently_become_null() {
        assert!(request(&envelope(json!({"key":"draft"}))).is_err());
        let explicit = request(&envelope(json!({"key":"draft","value":null}))).unwrap();
        assert!(explicit.changes[0].value.is_null());
        assert!(!explicit.changes[0].remove);
        let remove = request(&envelope(json!({"key":"draft","remove":true}))).unwrap();
        assert!(remove.changes[0].remove);
        for change in [
            json!({"key":"draft","remove":true,"value":null}),
            json!({"key":"draft","remove":1,"value":null}),
            json!({"key":"draft","value":null,"extra":true}),
            json!(null),
        ] {
            assert!(request(&envelope(change)).is_err());
        }
    }
    #[test]
    fn migration_keys_and_encoded_values_are_validated_before_authorization() {
        for key in [" __host_pages", "__host_pages", "draft ", "../draft"] {
            assert!(request(&envelope(json!({"key":key,"value":null}))).is_err());
        }
        assert!(
            request(&envelope(
                json!({"key":"draft","value":"\0".repeat(200000)})
            ))
            .is_err()
        );
        let mut extra = envelope(json!({"key":"draft","value":1}));
        extra["workspace"] = json!("other");
        assert!(request(&extra).is_err());
        assert!(
            super::super::normalize_component_request(
                "storage.migrations.commit".into(),
                envelope(json!({"key":"draft"}))
            )
            .is_err()
        );
    }
}
