//! Bounded task receipts, scoped to the exact plugin content and workspace grant identity.
use super::*;
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};
struct Entry {
    durable: Option<poem_plugins::task_ledger::Claim>,
    owner: String,
    method: String,
    params: Value,
    params_hash: String,
    params_size: usize,
    completed_at: Option<Instant>,
    outcome_unknown: bool,
    result_omitted: bool,
    session: Option<String>,
    control: poem_tools::ToolExecutionControl,
    result: Option<Result<Value, String>>,
    created: Instant,
}
static TASKS: OnceLock<Mutex<BTreeMap<String, Entry>>> = OnceLock::new();
// Retiring a receipt must not make a once-used mutation ID executable again.
// This process-lifetime ledger is bounded independently of retained inputs/results.
static ISSUED: OnceLock<Mutex<std::collections::BTreeSet<[u8; 32]>>> = OnceLock::new();
const MAX_ISSUED_IDS: usize = 65_536;
const MAX_RECEIPT_RESULT_BYTES: usize = 256 * 1024;
const MAX_RETAINED_INPUT_BYTES: usize = 16 * 1024 * 1024;

fn tasks() -> &'static Mutex<BTreeMap<String, Entry>> {
    TASKS.get_or_init(Mutex::default)
}
fn key(identity: &str, id: &str) -> Result<String, String> {
    poem_plugins::host_contract::validate_task_request_id(id)?;
    Ok(format!("{identity}:{id}"))
}
fn ensure_receipt_live(entry: &Entry) -> Result<(), String> {
    if entry
        .completed_at
        .is_some_and(|time| time.elapsed() >= Duration::from_secs(1800))
    {
        return Err("Task receipt expired; inspect actual state before retrying mutations".into());
    }
    Ok(())
}
#[cfg(test)]
pub fn begin(
    owner: &str,
    identity: &str,
    id: &str,
    method: &str,
    params: &Value,
) -> Result<
    (
        poem_tools::ToolExecutionControl,
        Option<Result<Value, String>>,
    ),
    String,
> {
    begin_inner(owner, identity, id, method, params, None)
}
pub fn begin_persisted(
    owner: &str,
    identity: &str,
    id: &str,
    method: &str,
    params: &Value,
    root: &Path,
    principal: &str,
) -> Result<
    (
        poem_tools::ToolExecutionControl,
        Option<Result<Value, String>>,
    ),
    String,
> {
    begin_inner(owner, identity, id, method, params, Some((root, principal)))
}
fn begin_inner(
    owner: &str,
    identity: &str,
    id: &str,
    method: &str,
    params: &Value,
    durable: Option<(&Path, &str)>,
) -> Result<
    (
        poem_tools::ToolExecutionControl,
        Option<Result<Value, String>>,
    ),
    String,
> {
    let key = key(identity, id)?;
    let input_size =
        poem_plugins::host_contract::request_encoded_size(params, MAX_RETAINED_INPUT_BYTES)?;
    let hash = poem_plugins::task_ledger::request_hash(params)?;
    let mut map = tasks().lock().map_err(|_| "Task store lock poisoned")?;
    if let Some(entry) = map.get(&key) {
        ensure_receipt_live(entry)?;
        if entry.method != method || entry.params_hash != hash {
            return Err("requestId already belongs to another operation".into());
        }
        if let Some(result) = &entry.result {
            return Ok((entry.control.clone(), Some(result.clone())));
        }
        return Err("Request already running; query tasks.status before retrying".into());
    }
    let digest: [u8; 32] = Sha256::digest(key.as_bytes()).into();
    let mut issued = if durable.is_none() {
        Some(
            ISSUED
                .get_or_init(Mutex::default)
                .lock()
                .map_err(|_| "Task request ledger lock poisoned")?,
        )
    } else {
        None
    };
    if let Some(issued) = &issued {
        if issued.contains(&digest) {
            return Err(
                "Task receipt expired or evicted; inspect actual state before retrying mutations"
                    .into(),
            );
        }
        if issued.len() >= MAX_ISSUED_IDS {
            return Err("Plugin task lifetime request limit reached".into());
        }
    }
    map.retain(|_, entry| ensure_receipt_live(entry).is_ok());
    loop {
        let retained: usize = map.values().map(|entry| entry.params_size).sum();
        if map.len() < 64 && retained.saturating_add(input_size) <= MAX_RETAINED_INPUT_BYTES {
            break;
        }
        if let Some(old) = map
            .iter()
            .filter(|(_, entry)| entry.result.is_some())
            .min_by_key(|(_, entry)| entry.created)
            .map(|(key, _)| key.clone())
        {
            map.remove(&old);
        } else {
            return Err("Too many running plugin tasks or retained inputs".into());
        }
    }
    let durable = durable
        .map(|(root, principal)| {
            poem_plugins::task_ledger::claim(root, principal, identity, id, method, &hash)
        })
        .transpose()?;
    if let Some(issued) = &mut issued {
        issued.insert(digest);
    }
    drop(issued);
    let control = poem_tools::ToolExecutionControl::new().with_context_id(id);
    map.insert(
        key,
        Entry {
            durable,
            owner: owner.into(),
            params: params.clone(),
            method: method.into(),
            params_hash: hash,
            params_size: input_size,
            completed_at: None,
            outcome_unknown: false,
            result_omitted: false,
            session: params
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            control: control.clone(),
            result: None,
            created: Instant::now(),
        },
    );
    Ok((control, None))
}
#[cfg(test)]
pub fn finish(identity: &str, id: &str, result: &Result<Value, String>) {
    let _ = finish_persisted(identity, id, result, false);
}
pub fn finish_persisted(
    identity: &str,
    id: &str,
    result: &Result<Value, String>,
    outcome_unknown: bool,
) -> Result<(), String> {
    finish_in(tasks(), identity, id, result, outcome_unknown)
}
fn finish_in(
    store: &Mutex<BTreeMap<String, Entry>>,
    identity: &str,
    id: &str,
    result: &Result<Value, String>,
    outcome_unknown: bool,
) -> Result<(), String> {
    let mut persistence_error = None;
    let mut delivery_error = None;
    {
        let mut map = store.lock().map_err(
            |_| "Task result store lock poisoned; outcome may be unknown; inspect actual state",
        )?;
        let entry = map.get_mut(&key(identity, id)?).ok_or(
            "Task receipt missing during completion; outcome may be unknown; inspect actual state",
        )?;
        let uncertain = outcome_unknown || entry.control.is_cancelled();
        if let Some(claim) = &entry.durable {
            use poem_plugins::task_ledger::{Status, complete};
            let status = if uncertain {
                Status::OutcomeUnknown
            } else if result.is_ok() {
                Status::Succeeded
            } else {
                Status::Failed
            };
            if let Err(error) = complete(claim, status) {
                persistence_error = Some(format!(
                    "Task result persistence failed; outcome may be unknown; inspect actual state: {error}"
                ));
            }
        }
        entry.outcome_unknown = uncertain || persistence_error.is_some();
        if entry.outcome_unknown && result.is_ok() {
            delivery_error = Some(
                "Task outcome is unknown; inspect affected state before retrying mutations"
                    .to_owned(),
            );
        }
        entry.result_omitted = !entry.outcome_unknown
            && result.as_ref().is_ok_and(|value| {
                poem_plugins::host_contract::request_encoded_size(value, MAX_RECEIPT_RESULT_BYTES)
                    .is_err()
            });
        entry.completed_at = Some(Instant::now());
        entry.result = Some(if let Some(error) = &persistence_error {
            Err(error.clone())
        } else if entry.outcome_unknown {
            Err("Task outcome is unknown; inspect affected state before retrying mutations".into())
        } else if entry.result_omitted {
            Err("Task completed; result exceeds 256 KiB receipt limit; inspect the session or tool output".into())
        } else {
            result.clone()
        });
    }
    if let Some(error) = persistence_error {
        return Err(error);
    }
    if let Some(error) = delivery_error {
        return Err(error);
    }
    Ok(())
}
pub fn inspect(identity: &str, id: &str, cancel: bool) -> Result<Value, String> {
    let key = key(identity, id)?;
    let map = tasks().lock().map_err(|_| "Task store lock poisoned")?;
    let entry = map
        .get(&key)
        .ok_or("Task not found in this plugin/workspace revision")?;
    ensure_receipt_live(entry)?;
    if cancel && entry.result.is_none() {
        entry.control.cancel();
    }
    let status = match &entry.result {
        Some(_) if entry.outcome_unknown => "cancelled_or_outcome_unknown",
        Some(_) if entry.result_omitted => "completed_result_unavailable",
        Some(Ok(_)) => "completed",
        Some(Err(_)) if entry.control.is_cancelled() || entry.outcome_unknown => {
            "cancelled_or_outcome_unknown"
        }
        Some(Err(_)) => "failed",
        None if entry.control.is_cancelled() => "cancellation_requested",
        None => "running",
    };
    Ok(
        json!({"requestId":id,"method":entry.method,"sessionId":entry.session,"status":status,"persistent":entry.durable.is_some(),"resultAvailable":entry.result.as_ref().is_some_and(Result::is_ok),"outcomeUnknown":entry.outcome_unknown,"result":entry.result.as_ref().and_then(|v|v.as_ref().ok()),"error":if entry.result_omitted{None}else{entry.result.as_ref().and_then(|v|v.as_ref().err())}}),
    )
}
#[cfg(test)]
mod task_tests {
    use super::*;
    // These fixtures deliberately age/evict receipts in one process-global
    // store. Keep fixtures isolated; production requests remain concurrent.
    static FIXTURE_LOCK: Mutex<()> = Mutex::new(());
    #[test]
    fn oversized_admission_preserves_existing_receipts_and_does_not_issue_id() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let identity = uuid::Uuid::new_v4().to_string();
        let params = json!({});
        begin("budget-test", &identity, "existing", "tools.call", &params).unwrap();
        finish(&identity, "existing", &Ok(json!({"value":"retained"})));
        let oversized = json!({"value":"\0".repeat(MAX_RETAINED_INPUT_BYTES/6+1)});
        assert!(
            begin(
                "budget-test",
                &identity,
                "oversized",
                "tools.call",
                &oversized
            )
            .unwrap_err()
            .contains("too large")
        );
        assert!(
            !tasks()
                .lock()
                .unwrap()
                .contains_key(&key(&identity, "oversized").unwrap())
        );
        let digest: [u8; 32] =
            Sha256::digest(key(&identity, "oversized").unwrap().as_bytes()).into();
        assert!(
            !ISSUED
                .get_or_init(Mutex::default)
                .lock()
                .unwrap()
                .contains(&digest)
        );
        assert_eq!(
            inspect(&identity, "existing", false).unwrap()["result"]["value"],
            "retained"
        );
    }
    fn emit_public_receipt(mut receipt: Value) {
        errors::sanitize_task_receipt(&mut receipt);
        assert!(
            poem_plugins::host_contract::TASK_RECEIPT_STATUSES
                .contains(&receipt["status"].as_str().unwrap())
        );
        println!(
            "PUBLIC_TASK_RECEIPT {}",
            serde_json::to_string(&receipt).unwrap()
        );
    }
    #[test]
    fn receipt_limit_counts_json_escaping_before_retaining_result() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let identity = uuid::Uuid::new_v4().to_string();
        let id = "receipt-budget";
        begin("budget-test", &identity, id, "tools.call", &json!({})).unwrap();
        let value = json!({"content":"\0".repeat(MAX_RECEIPT_RESULT_BYTES/6+1)});
        assert!(
            poem_plugins::host_contract::request_encoded_size(&value, MAX_RECEIPT_RESULT_BYTES)
                .is_err()
        );
        finish(&identity, id, &Ok(value));
        let receipt = inspect(&identity, id, false).unwrap();
        assert_eq!(receipt["status"], "completed_result_unavailable");
        assert!(receipt["result"].is_null());
        assert!(receipt["error"].is_null());
        assert_eq!(receipt["resultAvailable"], false);
        assert_eq!(receipt["outcomeUnknown"], false);
        emit_public_receipt(receipt);
        let (_, cached) = begin("budget-test", &identity, id, "tools.call", &json!({})).unwrap();
        assert!(
            cached.unwrap().unwrap_err().contains("Task completed"),
            "oversized successful operations must not execute again"
        );
        let root = tempfile::tempdir().unwrap();
        let durable_id = format!(
            "{}:receipt-budget-{}",
            poem_plugins::task_ledger::now_ms().unwrap(),
            uuid::Uuid::new_v4()
        );
        begin_persisted(
            "budget-test",
            &identity,
            &durable_id,
            "tools.call",
            &json!({}),
            root.path(),
            "budget-principal",
        )
        .unwrap();
        finish_persisted(
            &identity,
            &durable_id,
            &Ok(json!({"content":"\0".repeat(MAX_RECEIPT_RESULT_BYTES/6+1)})),
            false,
        )
        .unwrap();
        assert_eq!(
            inspect(&identity, &durable_id, false).unwrap()["status"],
            "completed_result_unavailable"
        );
        assert_eq!(
            poem_plugins::task_ledger::lookup(root.path(), "budget-principal", &durable_id)
                .unwrap()
                .unwrap()
                .status,
            poem_plugins::task_ledger::Status::Succeeded
        );
    }
    #[test]
    fn receipt_unknown_completion_never_caches_or_exports_success() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let identity = uuid::Uuid::new_v4().to_string();
        begin(
            "unknown-test",
            &identity,
            "unknown-completion",
            "tools.call",
            &json!({}),
        )
        .unwrap();
        assert!(
            finish_persisted(
                &identity,
                "unknown-completion",
                &Ok(json!({"private":"must not survive unknown outcome"})),
                true
            )
            .unwrap_err()
            .contains("unknown")
        );
        let receipt = inspect(&identity, "unknown-completion", false).unwrap();
        assert_eq!(receipt["status"], "cancelled_or_outcome_unknown");
        assert!(receipt["result"].is_null());
        assert_eq!(receipt["outcomeUnknown"], true);
        emit_public_receipt(receipt);
        assert!(
            begin(
                "unknown-test",
                &identity,
                "unknown-completion",
                "tools.call",
                &json!({})
            )
            .unwrap()
            .1
            .unwrap()
            .is_err()
        );
    }
    #[test]
    fn lost_or_poisoned_completion_store_never_reports_success() {
        let store = Mutex::new(BTreeMap::new());
        assert!(
            finish_in(&store, "identity", "missing", &Ok(Value::Null), false)
                .unwrap_err()
                .contains("missing")
        );
        let _ = std::panic::catch_unwind(|| {
            let _guard = store.lock().unwrap();
            panic!("fixture poison");
        });
        assert!(
            finish_in(&store, "identity", "missing", &Ok(Value::Null), false)
                .unwrap_err()
                .contains("poisoned")
        );
    }
    #[test]
    fn durable_admission_blocks_replay_after_memory_loss_and_records_uncertain_completion() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let identity = uuid::Uuid::new_v4().to_string();
        let id = format!(
            "{}:test-nonce-{}",
            poem_plugins::task_ledger::now_ms().unwrap(),
            uuid::Uuid::new_v4()
        );
        let params = json!({"name":"Read","_requestId":id});
        begin_persisted(
            "owner",
            &identity,
            &id,
            "tools.call",
            &params,
            root.path(),
            "principal",
        )
        .unwrap();
        finish_persisted(
            &identity,
            &id,
            &Err("Result withheld after workspace changed".into()),
            true,
        )
        .unwrap();
        assert_eq!(
            inspect(&identity, &id, false).unwrap()["status"],
            "cancelled_or_outcome_unknown"
        );
        tasks()
            .lock()
            .unwrap()
            .remove(&key(&identity, &id).unwrap());
        assert!(
            begin_persisted(
                "owner",
                "changed-revision",
                &id,
                "tools.call",
                &params,
                root.path(),
                "principal"
            )
            .is_err()
        );
        assert_eq!(
            poem_plugins::task_ledger::lookup(root.path(), "principal", &id)
                .unwrap()
                .unwrap()
                .status,
            poem_plugins::task_ledger::Status::OutcomeUnknown
        );
        let cancelled_id = format!(
            "{}:cancelled-success-{}",
            poem_plugins::task_ledger::now_ms().unwrap(),
            uuid::Uuid::new_v4()
        );
        let (control, _) = begin_persisted(
            "owner",
            &identity,
            &cancelled_id,
            "tools.call",
            &params,
            root.path(),
            "principal",
        )
        .unwrap();
        control.cancel();
        assert!(
            finish_persisted(
                &identity,
                &cancelled_id,
                &Ok(json!({"content":"late success"})),
                false
            )
            .is_err()
        );
        let receipt = inspect(&identity, &cancelled_id, false).unwrap();
        assert!(receipt["result"].is_null());
        assert_eq!(receipt["outcomeUnknown"], true);
        assert_eq!(
            poem_plugins::task_ledger::lookup(root.path(), "principal", &cancelled_id)
                .unwrap()
                .unwrap()
                .status,
            poem_plugins::task_ledger::Status::OutcomeUnknown
        );
    }
    #[test]
    fn expired_receipts_cannot_return_old_results_or_replay_mutations() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let identity = uuid::Uuid::new_v4().to_string();
        let params = json!({"name":"Read"});
        begin("expiry-test", &identity, "expired", "tools.call", &params).unwrap();
        finish(&identity, "expired", &Ok(json!({"content":"old"})));
        {
            let mut map = tasks().lock().unwrap();
            let entry = map.get_mut(&key(&identity, "expired").unwrap()).unwrap();
            entry.completed_at = Some(Instant::now() - Duration::from_secs(1801));
            assert_eq!(
                entry.params_size,
                serde_json::to_vec(&params).unwrap().len()
            );
        }
        assert!(
            inspect(&identity, "expired", false)
                .unwrap_err()
                .contains("expired")
        );
        assert!(authorization(&identity, "expired").is_err());
        begin("expiry-test", &identity, "unrelated", "tools.call", &params).unwrap();
        finish(&identity, "unrelated", &Ok(Value::Null));
        assert!(
            begin("expiry-test", &identity, "expired", "tools.call", &params)
                .err()
                .unwrap()
                .contains("expired")
        );
    }
    #[test]
    fn receipts_are_isolated_and_deduplicate_mutations() {
        let _fixture = FIXTURE_LOCK.lock().unwrap();
        let identity = uuid::Uuid::new_v4().to_string();
        let params = json!({"name":"Read"});
        let (control, _) = begin("test", &identity, "one", "tools.call", &params).unwrap();
        assert!(begin("test", &identity, "one", "tools.call", &params).is_err());
        assert!(inspect("other", "one", true).is_err());
        inspect(&identity, "one", true).unwrap();
        assert!(control.is_cancelled());
        finish(&identity, "one", &Ok(json!({"content":"done"})));
        assert!(
            begin("test", &identity, "one", "tools.call", &params)
                .unwrap()
                .1
                .unwrap()
                .is_err()
        );
        let cancelled = inspect(&identity, "one", false).unwrap();
        assert_eq!(cancelled["status"], "cancelled_or_outcome_unknown");
        assert!(cancelled["result"].is_null());
        emit_public_receipt(cancelled);
        begin("test", &identity, "known-success", "tools.call", &params).unwrap();
        finish(&identity, "known-success", &Ok(json!({"content":"done"})));
        assert_eq!(
            begin("test", &identity, "known-success", "tools.call", &params)
                .unwrap()
                .1
                .unwrap()
                .unwrap()["content"],
            "done"
        );
        emit_public_receipt(inspect(&identity, "known-success", false).unwrap());
        assert!(begin("test", &identity, "one", "chat.send", &params).is_err());
        // Completed large saves must be evicted rather than blocking new work for 30 minutes.
        let large = json!({"value":"x".repeat(1024*1024)});
        for i in 0..20 {
            let id = format!("large-{i}");
            begin("test", &identity, &id, "storage.set", &large).unwrap();
            finish(&identity, &id, &Ok(Value::Null));
        }
    }
}

pub fn authorization(identity: &str, id: &str) -> Result<(String, Value), String> {
    let map = tasks().lock().map_err(|_| "Task store lock poisoned")?;
    let entry = map.get(&key(identity, id)?).ok_or("Task not found")?;
    ensure_receipt_live(entry)?;
    Ok((entry.method.clone(), entry.params.clone()))
}
pub fn cancel_owner(owner: &str) -> Vec<String> {
    if let Ok(map) = tasks().lock() {
        let mut sessions = Vec::new();
        for entry in map.values().filter(|entry| {
            entry.owner == owner
                && entry.result.is_none()
                && !matches!(
                    entry.method.as_str(),
                    "extensions.remove" | "extensions.enable"
                )
        }) {
            entry.control.cancel();
            if entry.method == "chat.send" {
                if let Some(session) = &entry.session {
                    sessions.push(session.clone());
                }
            }
        }
        sessions
    } else {
        Vec::new()
    }
}
/// Permission revocation targets this exact content/workspace identity. Catalog
/// removal uses cancel_owner separately, including its self-management handling.
pub fn cancel_identity(identity: &str) -> Vec<String> {
    let Ok(map) = tasks().lock() else {
        return Vec::new();
    };
    let prefix = format!("{identity}:");
    let mut sessions = Vec::new();
    for (_, entry) in map
        .iter()
        .filter(|(key, entry)| key.starts_with(&prefix) && entry.result.is_none())
    {
        entry.control.cancel();
        if entry.method == "chat.send" {
            if let Some(session) = &entry.session {
                sessions.push(session.clone());
            }
        }
    }
    sessions
}
