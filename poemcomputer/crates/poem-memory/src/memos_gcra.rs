//! Native GCRA admission semantics matching MemOS Redis Lua microsecond clock.
use poem_config::memos_rate_limit::QpsLimitRule;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Wait {
        microseconds: u64,
    },
    Granted {
        next_tat: u64,
        ttl_milliseconds: u64,
    },
}
pub fn interval(rule: &QpsLimitRule) -> Result<u64, String> {
    rule.validate()?;
    Ok((1_000_000.0 / rule.qps).ceil() as u64)
}
/// `tat` is persisted theoretical arrival time. Denial must not mutate it.
pub fn evaluate(rule: &QpsLimitRule, now: u64, tat: Option<u64>) -> Result<Admission, String> {
    let interval = interval(rule)?;
    let tat = tat.unwrap_or(now);
    let tolerance = interval
        .checked_mul(
            u64::try_from(rule.burst)
                .map_err(|_| "invalid GCRA burst")?
                .checked_sub(1)
                .ok_or("invalid GCRA burst")?,
        )
        .ok_or("GCRA tolerance overflow")?;
    let earliest = tat.saturating_sub(tolerance);
    if earliest > now {
        return Ok(Admission::Wait {
            microseconds: earliest - now,
        });
    }
    let next_tat = tat
        .max(now)
        .checked_add(interval)
        .ok_or("GCRA clock overflow")?;
    let ttl = next_tat - now;
    let ttl_milliseconds = ttl / 1000 + u64::from(ttl % 1000 != 0);
    Ok(Admission::Granted {
        next_tat,
        ttl_milliseconds: ttl_milliseconds.max(1),
    })
}
/// Parse Redis state strictly; corrupted values must not reset quota silently.
pub fn parse_tat(value: Option<&str>) -> Result<Option<u64>, String> {
    value
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|_| "invalid GCRA persisted state".into())
        })
        .transpose()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn burst_capacity_wait_and_expiry_match_lua() {
        let mut rule = QpsLimitRule::default();
        rule.qps = 2.0;
        rule.burst = 3;
        let mut tat = None;
        for expected in [1_500_000, 2_000_000, 2_500_000] {
            let Admission::Granted {
                next_tat,
                ttl_milliseconds,
            } = evaluate(&rule, 1_000_000, tat).unwrap()
            else {
                panic!()
            };
            assert_eq!(next_tat, expected);
            assert_eq!(ttl_milliseconds, (expected - 1_000_000) / 1000);
            tat = Some(next_tat);
        }
        assert_eq!(
            evaluate(&rule, 1_000_000, tat).unwrap(),
            Admission::Wait {
                microseconds: 500_000
            }
        );
        assert_eq!(
            evaluate(&rule, 1_499_999, tat).unwrap(),
            Admission::Wait { microseconds: 1 }
        );
        assert!(matches!(
            evaluate(&rule, 1_500_000, tat).unwrap(),
            Admission::Granted {
                next_tat: 3_000_000,
                ..
            }
        ));
        assert!(matches!(
            evaluate(&rule, 10_000_000, tat).unwrap(),
            Admission::Granted {
                next_tat: 10_500_000,
                ..
            }
        ));
    }
    #[test]
    fn fraction_rounding_and_corruption_are_explicit() {
        let mut rule = QpsLimitRule::default();
        rule.qps = 3.0;
        rule.burst = 1;
        assert_eq!(interval(&rule).unwrap(), 333334);
        assert_eq!(
            evaluate(&rule, 0, None).unwrap(),
            Admission::Granted {
                next_tat: 333334,
                ttl_milliseconds: 334
            }
        );
        assert!(evaluate(&rule, u64::MAX, None).is_err());
        assert!(parse_tat(Some("garbage")).is_err());
        assert_eq!(parse_tat(None).unwrap(), None);
        assert_eq!(parse_tat(Some("123")).unwrap(), Some(123));
        rule.burst = 0;
        assert!(evaluate(&rule, 0, None).is_err());
    }
}
/// Atomic distributed backend must return (granted, wait_microseconds).
pub trait PermitBackend: Send + Sync {
    fn check(&self) -> Result<(bool, u64), String>;
    fn check_with_timeout(&self, _remaining: std::time::Duration) -> Result<(bool, u64), String> {
        self.check()
    }
    fn failure_can_open(&self, _error: &str) -> bool {
        true
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum QueueError {
    Full,
    Timeout,
    Unavailable,
    InvalidConfiguration,
}
pub struct PermitQueue {
    rule: QpsLimitRule,
    fail_open: bool,
    state: std::sync::Mutex<(u64, std::collections::VecDeque<u64>)>,
    changed: std::sync::Condvar,
}
struct Waiter<'a> {
    queue: &'a PermitQueue,
    id: u64,
}
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.queue.state.lock() {
            state.1.retain(|id| *id != self.id);
            self.queue.changed.notify_all();
        }
    }
}
impl PermitQueue {
    pub fn new(rule: QpsLimitRule, fail_open: bool) -> Result<Self, String> {
        rule.validate()?;
        Ok(Self {
            rule,
            fail_open,
            state: std::sync::Mutex::new((0, Default::default())),
            changed: Default::default(),
        })
    }
    pub fn pending_count(&self) -> usize {
        self.state.lock().map(|state| state.1.len()).unwrap_or(0)
    }
    pub fn acquire(
        &self,
        backend: &dyn PermitBackend,
        timeout: Option<std::time::Duration>,
    ) -> Result<(), QueueError> {
        use std::time::{Duration, Instant};
        let started = Instant::now();
        let timeout =
            timeout.unwrap_or_else(|| Duration::from_secs_f64(self.rule.max_wait_seconds));
        let deadline = started
            .checked_add(timeout)
            .ok_or(QueueError::InvalidConfiguration)?;
        let waiter = {
            let mut state = self.state.lock().map_err(|_| QueueError::Unavailable)?;
            if state.1.len() >= self.rule.queue_capacity as usize {
                return Err(QueueError::Full);
            }
            let id = state.0;
            state.0 = state.0.checked_add(1).ok_or(QueueError::Unavailable)?;
            state.1.push_back(id);
            Waiter { queue: self, id }
        };
        let mut next_check = started;
        loop {
            let mut state = self.state.lock().map_err(|_| QueueError::Unavailable)?;
            let now = Instant::now();
            if now >= deadline {
                return Err(QueueError::Timeout);
            }
            let head = state.1.front() == Some(&waiter.id);
            if !head || now < next_check {
                let delay = if head {
                    deadline.min(next_check) - now
                } else {
                    deadline - now
                };
                state = self
                    .changed
                    .wait_timeout(state, delay)
                    .map_err(|_| QueueError::Unavailable)?
                    .0;
                drop(state);
                continue;
            }
            drop(state);
            let reply = backend.check_with_timeout(deadline - now);
            let now = Instant::now();
            if now >= deadline {
                return Err(QueueError::Timeout);
            }
            match reply {
                Err(error) if self.fail_open && backend.failure_can_open(&error) => return Ok(()),
                Err(_) => return Err(QueueError::Unavailable),
                Ok((true, _)) => return Ok(()),
                Ok((false, 0)) => return Err(QueueError::Unavailable),
                Ok((false, wait)) => {
                    let jitter = rand::random::<f64>() * self.rule.wait_jitter_seconds;
                    let delay = Duration::from_micros(wait)
                        .checked_add(Duration::from_secs_f64(jitter))
                        .ok_or(QueueError::Unavailable)?;
                    next_check = now.checked_add(delay).ok_or(QueueError::Unavailable)?;
                }
            }
        }
    }
}
#[cfg(test)]
mod queue_tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Backend {
        checks: AtomicUsize,
        fail: bool,
    }
    impl PermitBackend for Backend {
        fn check(&self) -> Result<(bool, u64), String> {
            self.checks.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err("down".into())
            } else {
                Ok((false, 1000))
            }
        }
    }
    #[test]
    fn timeout_and_backend_failure_remove_waiters() {
        let rule = QpsLimitRule::default();
        let queue = PermitQueue::new(rule.clone(), false).unwrap();
        let backend = Backend {
            checks: AtomicUsize::new(0),
            fail: false,
        };
        assert_eq!(
            queue.acquire(&backend, Some(std::time::Duration::from_millis(10))),
            Err(QueueError::Timeout)
        );
        assert_eq!(queue.pending_count(), 0);
        let backend = Backend {
            checks: AtomicUsize::new(0),
            fail: true,
        };
        assert_eq!(queue.acquire(&backend, None), Err(QueueError::Unavailable));
        assert_eq!(queue.pending_count(), 0);
        assert!(
            PermitQueue::new(rule, true)
                .unwrap()
                .acquire(&backend, None)
                .is_ok()
        );
    }
    #[test]
    fn only_queue_head_checks_backend_and_capacity_is_bounded() {
        let mut rule = QpsLimitRule::default();
        rule.queue_capacity = 1;
        let queue = Arc::new(PermitQueue::new(rule, false).unwrap());
        struct Blocking {
            entered: std::sync::mpsc::Sender<()>,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl PermitBackend for Blocking {
            fn check(&self) -> Result<(bool, u64), String> {
                self.entered.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
                Ok((true, 0))
            }
        }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let backend = Arc::new(Blocking {
            entered: entered_tx,
            release: std::sync::Mutex::new(release_rx),
        });
        let worker = {
            let queue = queue.clone();
            let backend = backend.clone();
            std::thread::spawn(move || queue.acquire(backend.as_ref(), None))
        };
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(queue.pending_count(), 1);
        assert_eq!(queue.acquire(backend.as_ref(), None), Err(QueueError::Full));
        release_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), Ok(()));
        assert_eq!(queue.pending_count(), 0);
    }
}
#[cfg(test)]
mod late_reply_tests {
    use super::*;
    #[test]
    fn late_grant_consumes_backend_permit_but_returns_timeout() {
        struct Backend;
        impl PermitBackend for Backend {
            fn check(&self) -> Result<(bool, u64), String> {
                std::thread::sleep(std::time::Duration::from_millis(20));
                Ok((true, 0))
            }
        }
        let queue = PermitQueue::new(QpsLimitRule::default(), false).unwrap();
        assert_eq!(
            queue.acquire(&Backend, Some(std::time::Duration::from_millis(5))),
            Err(QueueError::Timeout)
        );
        assert_eq!(queue.pending_count(), 0);
    }
}
