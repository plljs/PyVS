//! Opt-in Redis 6.2+ service acceptance. No RESP fixture or Lua emulator.
use super::*;
use poem_sandbox::NetworkGuard;
use serde_json::json;
fn client() -> Arc<RedisGcraClient> {
    Arc::new(
        RedisGcraClient::new(
            std::env::var("MEMOS_REDIS_ACCEPTANCE_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            std::env::var("MEMOS_REDIS_ACCEPTANCE_PORT")
                .unwrap_or_else(|_| "26379".into())
                .parse()
                .unwrap(),
            0,
            None,
            Some(std::env::var("MEMOS_REDIS_ACCEPTANCE_PASSWORD").expect("real password required")),
            Duration::from_secs(10),
            false,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap(),
    )
}
fn namespace() -> String {
    format!(
        "memos_acceptance_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}
fn make_queue(client: Arc<RedisGcraClient>, ns: &str) -> RedisStreamsQueue {
    RedisStreamsQueue::new(
        client,
        format!("{ns}:stream"),
        "workers".into(),
        Duration::from_secs(10),
    )
    .unwrap()
    .with_task_tracking(ns)
    .unwrap()
}
struct Cleanup {
    client: Arc<RedisGcraClient>,
    namespaces: Vec<String>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let mut keys = Vec::new();
        for ns in &self.namespaces {
            for suffix in [
                "stream",
                "stream:retries",
                "task_meta",
                "task_payload",
                "rate",
                "task_items:627573696e657373",
            ] {
                keys.push(format!("{ns}:{suffix}"));
            }
        }
        let mut command = vec![b"DEL".as_slice()];
        command.extend(keys.iter().map(|key| key.as_bytes()));
        let _ = self
            .client
            .execute_command(&command, Duration::from_secs(10));
    }
}
fn fields(id: &str) -> BTreeMap<String, String> {
    [
        ("item_id".into(), id.into()),
        ("task_id".into(), "business".into()),
        ("cube_id".into(), "cube".into()),
        ("label".into(), "mem_read".into()),
        ("payload".into(), json!({"text":"source"}).to_string()),
    ]
    .into()
}
#[test]
#[ignore = "requires dedicated real Redis; run with --test-threads=1"]
fn real_redis_stream_tracking_reclaim_fencing_retry_and_isolation() {
    let client = client();
    let ns = namespace();
    let other = format!("{ns}_other");
    let _cleanup = Cleanup {
        client: client.clone(),
        namespaces: vec![ns.clone(), other.clone()],
    };
    let queue = make_queue(client.clone(), &ns);
    let isolated = make_queue(client.clone(), &other);
    let rate_key = format!("{ns}:rate");
    assert_eq!(client.check(&rate_key, 10_000_000, 1).unwrap(), (true, 0));
    let (admitted, delay) = client.check(&rate_key, 10_000_000, 1).unwrap();
    assert!(!admitted);
    assert!(delay > 0 && delay <= 10_000_000);
    let task = fields("one");
    let id = queue.enqueue(&task).unwrap();
    assert_eq!(queue.enqueue(&task).unwrap(), id);
    let mut changed = task.clone();
    changed.insert("payload".into(), "different".into());
    assert!(queue.enqueue(&changed).is_err());
    assert_eq!(
        queue.task_statuses(&["one".into()]).unwrap()[0]
            .as_ref()
            .unwrap()["status"],
        "waiting"
    );
    assert_eq!(queue.claim("worker-a", 1).unwrap()[0].id, id);
    assert!(!queue.acknowledge(&id, "worker-b").unwrap());
    assert!(
        !queue
            .transition_task(&id, "worker-a", "forged-item", None)
            .unwrap()
    );
    assert!(queue.renew(&id, "worker-a").unwrap().is_some());
    std::thread::sleep(Duration::from_millis(5));
    let reclaimed = queue
        .reclaim("worker-b", Duration::from_millis(1), "0-0", 10)
        .unwrap();
    assert_eq!(reclaimed.messages[0].id, id);
    assert!(queue.renew(&id, "worker-a").unwrap().is_none());
    assert!(!queue.acknowledge(&id, "worker-a").unwrap());
    assert!(queue.fail(&id, "worker-b", "handler failed", 0).unwrap());
    let failed = queue.task_statuses(&["one".into()]).unwrap()[0]
        .clone()
        .unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["retry_count"], 1);
    let retry = queue.claim("worker-c", 1).unwrap();
    assert_eq!(retry.len(), 1);
    assert_ne!(retry[0].id, id);
    assert_eq!(retry[0].fields, task);
    assert!(queue.acknowledge(&retry[0].id, "worker-c").unwrap());
    assert_eq!(
        queue.business_task_status("business").unwrap().unwrap()["status"],
        "completed"
    );
    assert_eq!(queue.all_task_statuses().unwrap().len(), 1);
    isolated.enqueue(&task).unwrap();
    assert_eq!(
        isolated.task_statuses(&["one".into()]).unwrap()[0]
            .as_ref()
            .unwrap()["status"],
        "waiting"
    );
    assert_eq!(
        queue.task_statuses(&["one".into()]).unwrap()[0]
            .as_ref()
            .unwrap()["status"],
        "completed"
    );
    let cancel_id = queue.enqueue(&fields("cancelled-item")).unwrap();
    assert_eq!(queue.claim("cancel-owner", 1).unwrap()[0].id, cancel_id);
    assert!(
        !queue
            .cancel_task(&cancel_id, "stale-owner", "cancelled-item")
            .unwrap()
    );
    assert!(
        !queue
            .cancel_task(&cancel_id, "cancel-owner", "forged-item")
            .unwrap()
    );
    assert!(
        queue
            .cancel_task(&cancel_id, "cancel-owner", "cancelled-item")
            .unwrap()
    );
    assert_eq!(
        queue.task_statuses(&["cancelled-item".into()]).unwrap()[0]
            .as_ref()
            .unwrap()["status"],
        "cancelled"
    );
    assert_eq!(
        queue.business_task_status("business").unwrap().unwrap()["status"],
        "cancelled"
    );
    assert!(
        !queue
            .fail(&cancel_id, "cancel-owner", "late failure", 0)
            .unwrap()
    );
    assert!(queue.claim("after-cancel", 10).unwrap().is_empty());
    queue.enqueue(&fields("two")).unwrap();
    queue.enqueue(&fields("three")).unwrap();
    let mut claimed = std::thread::scope(|scope| {
        let a = scope.spawn(|| queue.claim("parallel-a", 1).unwrap());
        let b = scope.spawn(|| queue.claim("parallel-b", 1).unwrap());
        let mut values = a.join().unwrap();
        values.extend(b.join().unwrap());
        values
    });
    claimed.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(claimed.len(), 2);
    assert_ne!(claimed[0].id, claimed[1].id);
}
#[cfg(windows)]
#[test]
#[ignore = "restarts dedicated Redis via MEMOS_REDIS_ACCEPTANCE_WSL_SCRIPT; run serially"]
fn real_redis_aof_preserves_pending_delivery_and_owner_fence_across_restart() {
    let script = std::env::var("MEMOS_REDIS_ACCEPTANCE_WSL_SCRIPT")
        .expect("dedicated restart script required");
    let client = client();
    let ns = namespace();
    let _cleanup = Cleanup {
        client: client.clone(),
        namespaces: vec![ns.clone()],
    };
    let queue = make_queue(client, &ns);
    let id = queue.enqueue(&fields("pending")).unwrap();
    assert_eq!(queue.claim("before-restart", 1).unwrap()[0].id, id);
    for args in [vec![script.as_str(), "stop"], vec![script.as_str()]] {
        let status = std::process::Command::new("wsl.exe")
            .args(["-d", "Ubuntu", "--", "sh"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }
    assert_eq!(
        queue.task_statuses(&["pending".into()]).unwrap()[0]
            .as_ref()
            .unwrap()["status"],
        "in_progress"
    );
    let reclaimed = queue
        .reclaim("after-restart", Duration::from_millis(1), "0-0", 10)
        .unwrap();
    assert_eq!(reclaimed.messages[0].id, id);
    assert!(!queue.acknowledge(&id, "before-restart").unwrap());
    assert!(queue.acknowledge(&id, "after-restart").unwrap());
    assert_eq!(
        queue.task_statuses(&["pending".into()]).unwrap()[0]
            .as_ref()
            .unwrap()["status"],
        "completed"
    );
}
