//! Process-local fair admission. Payloads never enter the scheduler.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::oneshot;
#[derive(Clone, Copy)]
pub enum Class {
    Execution,
    Status,
    Cancel,
}
impl Class {
    fn index(self) -> usize {
        match self {
            Self::Execution => 0,
            Self::Status => 1,
            Self::Cancel => 2,
        }
    }
}
pub struct Scope {
    pub plugin_id: String,
    pub revocation_key: String,
}
struct Ticket {
    id: String,
    owner: String,
    request: String,
    method: String,
    scope: Scope,
    bytes: usize,
    ready: oneshot::Sender<()>,
}
struct Lane {
    active: BTreeMap<String, (String, String)>,
    queue: VecDeque<Ticket>,
    last_owner: String,
    limit: usize,
    per_owner: usize,
    max_queue: usize,
    max_owner_queue: usize,
    max_queue_bytes: usize,
}
impl Lane {
    fn new(
        limit: usize,
        per_owner: usize,
        max_queue: usize,
        max_owner_queue: usize,
        max_queue_bytes: usize,
    ) -> Self {
        Self {
            active: BTreeMap::new(),
            queue: VecDeque::new(),
            last_owner: String::new(),
            limit,
            per_owner,
            max_queue,
            max_owner_queue,
            max_queue_bytes,
        }
    }
    fn pump(&mut self) {
        while self.active.len() < self.limit {
            let eligible: BTreeSet<_> = self
                .queue
                .iter()
                .filter(|item| {
                    self.active
                        .values()
                        .filter(|(owner, _)| owner == &item.owner)
                        .count()
                        < self.per_owner
                })
                .map(|item| item.owner.clone())
                .collect();
            let Some(owner) = eligible
                .iter()
                .find(|owner| *owner > &self.last_owner)
                .or_else(|| eligible.first())
                .cloned()
            else {
                break;
            };
            let index = self
                .queue
                .iter()
                .position(|item| item.owner == owner)
                .unwrap();
            let item = self.queue.remove(index).unwrap();
            self.last_owner = owner.clone();
            self.active.insert(item.id.clone(), (owner, item.request));
            if item.ready.send(()).is_err() {
                self.active.remove(&item.id);
            }
        }
    }
}
pub struct Scheduler {
    lanes: Mutex<[Lane; 3]>,
    management: Mutex<BTreeMap<String, usize>>,
}
pub struct ManagementGuard {
    scheduler: Arc<Scheduler>,
    plugin_id: String,
}
impl Drop for ManagementGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.scheduler.management.lock() {
            if let Some(count) = map.get_mut(&self.plugin_id) {
                *count -= 1;
                if *count == 0 {
                    map.remove(&self.plugin_id);
                }
            }
        }
    }
}
pub struct Lease {
    scheduler: Arc<Scheduler>,
    class: Class,
    id: String,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut lanes) = self.scheduler.lanes.lock() {
            let lane = &mut lanes[self.class.index()];
            lane.active.remove(&self.id);
            lane.queue.retain(|item| item.id != self.id);
            lane.pump();
        }
    }
}
impl Scheduler {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            lanes: Mutex::new([
                Lane::new(8, 2, 64, 8, 64 * 1024 * 1024),
                Lane::new(4, 1, 16, 4, 16 * 1024 * 1024),
                Lane::new(2, 1, 16, 4, 8 * 1024 * 1024),
            ]),
            management: Mutex::new(BTreeMap::new()),
        })
    }
    pub fn begin_management(self: &Arc<Self>, id: &str) -> Result<ManagementGuard, String> {
        let id = id.trim();
        if id.is_empty() || id.len() > 512 {
            return Err("Invalid plugin management identity".into());
        }
        let mut map = self
            .management
            .lock()
            .map_err(|_| "Plugin management admission unavailable")?;
        if !map.contains_key(id) && map.len() >= 128 {
            return Err("Plugin management quota exceeded".into());
        }
        let mut lanes = self
            .lanes
            .lock()
            .map_err(|_| "Plugin scheduler unavailable")?;
        let count = map
            .get(id)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("Plugin management quota exceeded")?;
        if count > 4 {
            return Err("Plugin management quota exceeded".into());
        }
        map.insert(id.into(), count);
        for lane in lanes.iter_mut() {
            lane.queue.retain(|item| item.scope.plugin_id != id);
            lane.pump();
        }
        Ok(ManagementGuard {
            scheduler: self.clone(),
            plugin_id: id.into(),
        })
    }
    pub fn ensure_execution_allowed(&self, id: &str) -> Result<(), String> {
        let map = self
            .management
            .lock()
            .map_err(|_| "Plugin management admission unavailable")?;
        if map.contains_key(id) {
            return Err("Plugin management conflict; no operation was started".into());
        }
        Ok(())
    }
    #[cfg(test)]
    pub async fn acquire(
        self: &Arc<Self>,
        owner: String,
        request: String,
        class: Class,
        bytes: usize,
        method: String,
    ) -> Result<Lease, String> {
        let scope = Scope {
            plugin_id: owner.clone(),
            revocation_key: owner.clone(),
        };
        self.acquire_scoped(owner, request, class, bytes, method, scope)
            .await
    }
    pub async fn acquire_scoped(
        self: &Arc<Self>,
        owner: String,
        request: String,
        class: Class,
        bytes: usize,
        method: String,
        scope: Scope,
    ) -> Result<Lease, String> {
        let (sender, receiver) = oneshot::channel();
        let id = uuid::Uuid::new_v4().to_string();
        let lease = {
            let management = self
                .management
                .lock()
                .map_err(|_| "Plugin management admission unavailable")?;
            if management.contains_key(&scope.plugin_id) {
                return Err("Plugin management conflict; no operation was started".into());
            }
            let mut lanes = self
                .lanes
                .lock()
                .map_err(|_| "Plugin scheduler unavailable")?;
            let lane = &mut lanes[class.index()];
            if bytes > 8 * 1024 * 1024
                || lane
                    .queue
                    .iter()
                    .map(|item| item.bytes)
                    .sum::<usize>()
                    .saturating_add(bytes)
                    > lane.max_queue_bytes
                || lane.queue.len() >= lane.max_queue
                || lane.queue.iter().filter(|item| item.owner == owner).count()
                    >= lane.max_owner_queue
            {
                return Err(
                    "Plugin scheduler queue quota exceeded; no operation was started".into(),
                );
            }
            let owners: BTreeSet<_> = lane
                .active
                .values()
                .map(|(owner, _)| owner)
                .chain(lane.queue.iter().map(|item| &item.owner))
                .collect();
            if !owners.contains(&owner) && owners.len() >= 128 {
                return Err(
                    "Plugin scheduler principal quota exceeded; no operation was started".into(),
                );
            }
            lane.queue.push_back(Ticket {
                id: id.clone(),
                owner,
                request,
                method,
                scope,
                bytes,
                ready: sender,
            });
            lane.pump();
            Lease {
                scheduler: self.clone(),
                class,
                id,
            }
        };
        // Dropping this future, timeout or error drops the reservation too, including
        // the window between oneshot delivery and construction of the caller result.
        match tokio::time::timeout(Duration::from_secs(30), receiver).await {
            Ok(Ok(())) => Ok(lease),
            Ok(Err(_)) => {
                Err("Plugin request cancelled while queued; no operation was started".into())
            }
            Err(_) => {
                Err("Plugin scheduler queue deadline exceeded; no operation was started".into())
            }
        }
    }
    pub fn cancel_queued(&self, owner: &str, request: &str) -> bool {
        let Ok(mut lanes) = self.lanes.lock() else {
            return false;
        };
        if lanes.iter().any(|lane| {
            lane.active
                .values()
                .any(|(o, r)| o == owner && r == request)
        }) {
            return false;
        }
        let mut removed = false;
        for lane in lanes.iter_mut() {
            let before = lane.queue.len();
            lane.queue
                .retain(|item| item.owner != owner || item.request != request);
            removed |= before != lane.queue.len();
            lane.pump();
        }
        removed
    }
    pub fn cancel_scope(&self, key: &str) -> usize {
        self.cancel_matching(|item| item.scope.revocation_key == key)
    }
    pub fn cancel_plugin(&self, id: &str) -> usize {
        self.cancel_matching(|item| item.scope.plugin_id == id)
    }
    fn cancel_matching(&self, mut matches: impl FnMut(&Ticket) -> bool) -> usize {
        let Ok(mut lanes) = self.lanes.lock() else {
            return 0;
        };
        let mut removed = 0;
        for lane in lanes.iter_mut() {
            let before = lane.queue.len();
            lane.queue.retain(|item| !matches(item));
            removed += before - lane.queue.len();
            lane.pump();
        }
        removed
    }
    pub fn queued_method(&self, owner: &str, request: &str) -> Option<String> {
        let lanes = self.lanes.lock().ok()?;
        if lanes.iter().any(|lane| {
            lane.active
                .values()
                .any(|(o, r)| o == owner && r == request)
        }) {
            return None;
        }
        lanes
            .iter()
            .flat_map(|lane| lane.queue.iter())
            .find(|item| item.owner == owner && item.request == request)
            .map(|item| item.method.clone())
    }
    #[cfg(test)]
    fn is_queued(&self, owner: &str, request: &str) -> bool {
        self.queued_method(owner, request).is_some()
    }
    pub fn snapshot(&self) -> serde_json::Value {
        match self.lanes.lock() {
            Ok(lanes) => {
                serde_json::json!({"scope":"process","fairness":"round_robin_principal_fifo","queueDeadlineSeconds":30,"lanes":lanes.iter().enumerate().map(|(index,lane)|serde_json::json!({"name":(["execution","status","cancel"][index]),"active":lane.active.len(),"queued":lane.queue.len(),"maxActive":lane.limit,"maxActivePerPrincipal":lane.per_owner,"queuedBytes":lane.queue.iter().map(|item|item.bytes).sum::<usize>(),"maxQueuedBytes":lane.max_queue_bytes,"maxQueued":lane.max_queue,"maxQueuedPerPrincipal":lane.max_owner_queue})).collect::<Vec<_>>()})
            }
            Err(_) => serde_json::json!({"scope":"process","unavailable":true}),
        }
    }
}
pub fn shared() -> &'static Arc<Scheduler> {
    static INSTANCE: OnceLock<Arc<Scheduler>> = OnceLock::new();
    INSTANCE.get_or_init(Scheduler::new)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn management_blocks_new_admission_until_last_guard_drops() {
        let scheduler = Scheduler::new();
        let first = scheduler.begin_management("plugin").unwrap();
        let second = scheduler.begin_management("plugin").unwrap();
        let third = scheduler.begin_management("plugin").unwrap();
        let fourth = scheduler.begin_management("plugin").unwrap();
        assert!(scheduler.begin_management("plugin").is_err());
        drop((third, fourth));
        for class in [Class::Execution, Class::Status, Class::Cancel] {
            assert!(
                scheduler
                    .acquire_scoped(
                        "owner".into(),
                        "request".into(),
                        class,
                        1,
                        "tools.call".into(),
                        Scope {
                            plugin_id: "plugin".into(),
                            revocation_key: "scope".into()
                        }
                    )
                    .await
                    .is_err()
            );
        }
        let other = scheduler
            .acquire_scoped(
                "other".into(),
                "other".into(),
                Class::Execution,
                1,
                "tools.call".into(),
                Scope {
                    plugin_id: "other-plugin".into(),
                    revocation_key: "other".into(),
                },
            )
            .await
            .unwrap();
        drop(first);
        assert!(scheduler.ensure_execution_allowed("plugin").is_err());
        drop(second);
        scheduler.ensure_execution_allowed("plugin").unwrap();
        let resumed = scheduler
            .acquire_scoped(
                "owner".into(),
                "resumed".into(),
                Class::Execution,
                1,
                "tools.call".into(),
                Scope {
                    plugin_id: "plugin".into(),
                    revocation_key: "scope".into(),
                },
            )
            .await
            .unwrap();
        drop((other, resumed));
        assert_eq!(scheduler.snapshot()["lanes"][0]["active"], 0);
    }
    #[tokio::test]
    async fn blocking_worker_keeps_management_guard_after_waiter_aborts() {
        let scheduler = Scheduler::new();
        let guard = scheduler.begin_management("plugin").unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            started_tx.send(()).unwrap();
            finish_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.abort();
        assert!(scheduler.ensure_execution_allowed("plugin").is_err());
        finish_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .unwrap()
            .unwrap();
        scheduler.ensure_execution_allowed("plugin").unwrap();
    }
    #[tokio::test]
    async fn plugin_catalog_cancellation_clears_all_its_queued_scopes_only() {
        let scheduler = Scheduler::new();
        let a = scheduler
            .acquire(
                "owner".into(),
                "active-a".into(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let b = scheduler
            .acquire(
                "owner".into(),
                "active-b".into(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let mut pending = Vec::new();
        for (request, plugin, key) in [
            ("old", "removed", "old-scope"),
            ("new", "removed", "new-scope"),
            ("other", "other-plugin", "other-scope"),
        ] {
            let s = scheduler.clone();
            pending.push(tokio::spawn(async move {
                s.acquire_scoped(
                    "owner".into(),
                    request.into(),
                    Class::Execution,
                    10,
                    "tools.call".into(),
                    Scope {
                        plugin_id: plugin.into(),
                        revocation_key: key.into(),
                    },
                )
                .await
            }));
        }
        tokio::task::yield_now().await;
        assert_eq!(scheduler.snapshot()["lanes"][0]["queued"], 3);
        assert_eq!(scheduler.cancel_plugin("removed"), 2);
        assert_eq!(scheduler.cancel_plugin("removed"), 0);
        let other = pending.pop().unwrap();
        for task in pending {
            assert!(
                tokio::time::timeout(Duration::from_secs(1), task)
                    .await
                    .unwrap()
                    .unwrap()
                    .is_err()
            );
        }
        assert!(scheduler.is_queued("owner", "other"));
        assert_eq!(scheduler.snapshot()["lanes"][0]["queuedBytes"], 10);
        drop((a, b));
        drop(
            tokio::time::timeout(Duration::from_secs(1), other)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
        );
        assert_eq!(scheduler.snapshot()["lanes"][0]["active"], 0);
    }
    #[tokio::test]
    async fn revocation_removes_only_matching_scope_and_wakes_waiters() {
        let scheduler = Scheduler::new();
        let a = scheduler
            .acquire(
                "owner".into(),
                "active-a".into(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let b = scheduler
            .acquire(
                "owner".into(),
                "active-b".into(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let old = {
            let s = scheduler.clone();
            tokio::spawn(async move {
                s.acquire_scoped(
                    "owner".into(),
                    "old".into(),
                    Class::Execution,
                    10,
                    "tools.call".into(),
                    Scope {
                        plugin_id: "plugin".into(),
                        revocation_key: "old-scope".into(),
                    },
                )
                .await
            })
        };
        let current = {
            let s = scheduler.clone();
            tokio::spawn(async move {
                s.acquire_scoped(
                    "owner".into(),
                    "current".into(),
                    Class::Execution,
                    20,
                    "tools.call".into(),
                    Scope {
                        plugin_id: "plugin".into(),
                        revocation_key: "current-scope".into(),
                    },
                )
                .await
            })
        };
        tokio::task::yield_now().await;
        assert!(scheduler.is_queued("owner", "old"));
        assert!(scheduler.is_queued("owner", "current"));
        assert_eq!(scheduler.cancel_scope("old-scope"), 1);
        assert_eq!(scheduler.cancel_scope("old-scope"), 0);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), old)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert!(scheduler.is_queued("owner", "current"));
        assert_eq!(scheduler.snapshot()["lanes"][0]["queuedBytes"], 20);
        drop((a, b));
        drop(
            tokio::time::timeout(Duration::from_secs(1), current)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
        );
        assert_eq!(scheduler.snapshot()["lanes"][0]["queued"], 0);
        assert_eq!(scheduler.snapshot()["lanes"][0]["active"], 0);
    }
    #[tokio::test]
    async fn cancellation_releases_waiters_and_control_has_separate_capacity() {
        let scheduler = Scheduler::new();
        let a = scheduler
            .acquire(
                "a".into(),
                uuid::Uuid::new_v4().to_string(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let b = scheduler
            .acquire(
                "a".into(),
                uuid::Uuid::new_v4().to_string(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let task = {
            let s = scheduler.clone();
            tokio::spawn(async move {
                s.acquire(
                    "a".into(),
                    uuid::Uuid::new_v4().to_string(),
                    Class::Execution,
                    1,
                    "tools.call".into(),
                )
                .await
            })
        };
        tokio::task::yield_now().await;
        assert_eq!(scheduler.snapshot()["lanes"][0]["queued"], 1);
        let cancel = scheduler
            .acquire(
                "a".into(),
                uuid::Uuid::new_v4().to_string(),
                Class::Cancel,
                1,
                "tasks.cancel".into(),
            )
            .await
            .unwrap();
        task.abort();
        let _ = task.await;
        assert_eq!(scheduler.snapshot()["lanes"][0]["queued"], 0);
        drop((a, b, cancel));
        assert_eq!(scheduler.snapshot()["lanes"][0]["active"], 0);
    }
    #[tokio::test]
    async fn another_principal_bypasses_a_saturated_owner_and_dropped_grants_do_not_leak() {
        let scheduler = Scheduler::new();
        let a = scheduler
            .acquire(
                "a".into(),
                uuid::Uuid::new_v4().to_string(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let b = scheduler
            .acquire(
                "a".into(),
                uuid::Uuid::new_v4().to_string(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let waiter = {
            let s = scheduler.clone();
            tokio::spawn(async move {
                s.acquire(
                    "a".into(),
                    uuid::Uuid::new_v4().to_string(),
                    Class::Execution,
                    1,
                    "tools.call".into(),
                )
                .await
            })
        };
        tokio::task::yield_now().await;
        let other = scheduler
            .acquire(
                "b".into(),
                uuid::Uuid::new_v4().to_string(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        drop(a);
        waiter.abort();
        let _ = waiter.await;
        drop((b, other));
        assert_eq!(scheduler.snapshot()["lanes"][0]["active"], 0);
        assert_eq!(scheduler.snapshot()["lanes"][0]["queued"], 0);
    }
    #[tokio::test]
    async fn queued_cancel_is_owner_scoped_and_weight_rejection_does_not_reserve() {
        let scheduler = Scheduler::new();
        let a = scheduler
            .acquire(
                "a".into(),
                "active-1".into(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let b = scheduler
            .acquire(
                "a".into(),
                "active-2".into(),
                Class::Execution,
                1,
                "tools.call".into(),
            )
            .await
            .unwrap();
        let waiter = {
            let s = scheduler.clone();
            tokio::spawn(async move {
                s.acquire(
                    "a".into(),
                    "queued".into(),
                    Class::Execution,
                    1,
                    "tools.call".into(),
                )
                .await
            })
        };
        tokio::task::yield_now().await;
        assert!(scheduler.is_queued("a", "queued"));
        assert!(!scheduler.cancel_queued("other", "queued"));
        assert!(scheduler.cancel_queued("a", "queued"));
        assert!(waiter.await.unwrap().is_err());
        assert!(
            scheduler
                .acquire(
                    "a".into(),
                    "oversize".into(),
                    Class::Execution,
                    8 * 1024 * 1024 + 1,
                    "tools.call".into()
                )
                .await
                .is_err()
        );
        drop((a, b));
        assert_eq!(scheduler.snapshot()["lanes"][0]["active"], 0);
        assert_eq!(scheduler.snapshot()["lanes"][0]["queued"], 0);
    }
}
