//! Native quota registry and guarded Redis admission adapter for MemOS LLMs.
use poem_api::memos_redis_gcra::RedisGcraClient;
use poem_config::memos_rate_limit::{LlmRateLimitConfig, QpsLimitRule};
use poem_i18n::{t, t_with_params};
use poem_memory::memos_gcra::{PermitBackend, PermitQueue};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock};
struct Backend {
    client: RedisGcraClient,
    key: String,
    interval: u64,
    burst: u64,
}
impl PermitBackend for Backend {
    fn check(&self) -> Result<(bool, u64), String> {
        self.client.check(&self.key, self.interval, self.burst)
    }
    fn check_with_timeout(&self, remaining: std::time::Duration) -> Result<(bool, u64), String> {
        self.client
            .check_with_timeout(&self.key, self.interval, self.burst, remaining)
    }
    fn failure_can_open(&self, error: &str) -> bool {
        !poem_api::memos_redis_gcra::is_security_denial(error)
    }
}
struct Pool {
    queue: Arc<PermitQueue>,
    settings: Value,
}
pub struct Limiter {
    queue: Arc<PermitQueue>,
    backend: Backend,
    pub rule: QpsLimitRule,
}
impl Limiter {
    pub fn acquire(&self, remaining: Option<std::time::Duration>) -> Result<(), String> {
        self.queue
            .acquire(&self.backend, remaining)
            .map_err(|error| {
                let detail = format!("{error:?}");
                t_with_params(
                    "cli.memosRateRuntime.llmAdmission",
                    &[("error", detail.as_str())],
                )
            })
    }
    pub fn pending_count(&self) -> usize {
        self.queue.pending_count()
    }
}
pub fn bind(
    config: &LlmRateLimitConfig,
    model: &str,
    guard: poem_sandbox::NetworkGuard,
) -> Result<Option<Limiter>, String> {
    let Some(rule) = config.rule_for(model)? else {
        return Ok(None);
    };
    let value = config.to_value();
    let host = value["redis_host"]
        .as_str()
        .ok_or_else(|| t("cli.memosRateRuntime.requiresRedisHost"))?;
    let key = format!(
        "{}:{model}",
        value["key_prefix"]
            .as_str()
            .ok_or_else(|| t("cli.memosRateRuntime.prefixMissing"))?
    );
    let port = u16::try_from(
        value["redis_port"]
            .as_i64()
            .ok_or_else(|| t("cli.memosRateRuntime.portMissing"))?,
    )
    .map_err(|_| t("cli.memosRateRuntime.portInvalid"))?;
    let db = u32::try_from(
        value["redis_db"]
            .as_i64()
            .ok_or_else(|| t("cli.memosRateRuntime.databaseMissing"))?,
    )
    .map_err(|_| t("cli.memosRateRuntime.databaseInvalid"))?;
    let username = value["redis_username"].as_str().map(str::to_owned);
    let password = value["redis_password"].as_str().map(str::to_owned);
    let timeout = std::time::Duration::from_secs_f64(
        value["redis_socket_timeout"]
            .as_f64()
            .ok_or_else(|| t("cli.memosRateRuntime.timeoutMissing"))?,
    );
    let ssl = value["redis_ssl"]
        .as_bool()
        .ok_or_else(|| t("cli.memosRateRuntime.tlsMissing"))?;
    // Validate caller policy before registry access; fail-open never bypasses network policy.
    let client = RedisGcraClient::new(
        host.into(),
        port,
        db,
        username.clone(),
        password.clone(),
        timeout,
        ssl,
        guard,
    )?;
    let identity = json!([host, port, db, username, password, ssl, key]).to_string();
    let settings = json!([
        rule.qps,
        rule.burst,
        rule.queue_capacity,
        rule.wait_jitter_seconds,
        value["failure_mode"],
        value["redis_socket_timeout"]
    ]);
    static POOLS: OnceLock<Mutex<std::collections::BTreeMap<String, Pool>>> = OnceLock::new();
    let mut pools = POOLS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| t("cli.memosRateRuntime.registryUnavailable"))?;
    let queue = if let Some(pool) = pools.get(&identity) {
        if pool.settings != settings {
            return Err(t("cli.memosRateRuntime.conflictingSettings"));
        }
        pool.queue.clone()
    } else {
        if pools.len() >= 1024 {
            return Err(t("cli.memosRateRuntime.capacityExceeded"));
        }
        let queue = Arc::new(PermitQueue::new(
            rule.clone(),
            value["failure_mode"] == "open",
        )?);
        pools.insert(
            identity,
            Pool {
                queue: queue.clone(),
                settings,
            },
        );
        queue
    };
    Ok(Some(Limiter {
        queue,
        backend: Backend {
            client,
            key,
            interval: poem_memory::memos_gcra::interval(&rule)?,
            burst: rule.burst as u64,
        },
        rule,
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_quota_conflicts_and_network_denial_are_explicit() {
        let model = format!("test-{}", uuid::Uuid::new_v4());
        let value = json!({"enabled":true,"redis_host":"127.0.0.1","redis_port":1,"rules":{model.clone():{"qps":2.0}}});
        let config = LlmRateLimitConfig::parse(&value).unwrap();
        let guard = || {
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests()
        };
        let first = bind(&config, &model, guard()).unwrap().unwrap();
        assert!(
            !first
                .backend
                .failure_can_open("Redis TLS certificate validation failed")
        );
        assert!(
            !first
                .backend
                .failure_can_open("Redis resolved address blocked by policy")
        );
        assert!(first.backend.failure_can_open("Redis connection failed"));
        let second = bind(&config, &model, guard()).unwrap().unwrap();
        assert!(Arc::ptr_eq(&first.queue, &second.queue));
        let mut changed = value;
        changed["rules"][&model]["qps"] = json!(3.0);
        assert!(
            bind(
                &LlmRateLimitConfig::parse(&changed).unwrap(),
                &model,
                guard()
            )
            .is_err()
        );
        assert!(
            bind(
                &config,
                &model,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
            )
            .is_err()
        );
        assert!(bind(&config, "unselected", guard()).unwrap().is_none());
    }
    #[test]
    fn resolved_policy_denial_cannot_fail_open() {
        let model = format!("guard-{}", uuid::Uuid::new_v4());
        let config=LlmRateLimitConfig::parse(&json!({"enabled":true,"redis_host":"localhost","redis_port":9,"failure_mode":"open","rules":{model.clone():{}}})).unwrap();
        let mut guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
            .with_loopback_for_tests();
        // The configured DNS name is allowed; its actual destination is forbidden.
        guard.block_domain("127.0.0.1");
        let limiter = bind(&config, &model, guard).unwrap().unwrap();
        assert!(
            limiter
                .acquire(Some(std::time::Duration::from_secs(2)))
                .is_err()
        );
        assert_eq!(limiter.pending_count(), 0);
    }
    #[test]
    fn actual_redis_read_uses_remaining_admission_deadline_in_both_failure_modes() {
        use std::io::{BufReader, Write};
        for failure in ["open", "closed"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                poem_api::memos_redis_resp::read_reply(&mut reader).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(200));
                let _ = reader.get_mut().write_all(b"*2\r\n:1\r\n:0\r\n");
            });
            let model = format!("deadline-{}", uuid::Uuid::new_v4());
            let config=LlmRateLimitConfig::parse(&json!({"enabled":true,"redis_host":"127.0.0.1","redis_port":port,"redis_socket_timeout":2.0,"failure_mode":failure,"rules":{model.clone():{}}})).unwrap();
            let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests();
            let limiter = bind(&config, &model, guard).unwrap().unwrap();
            let started = std::time::Instant::now();
            assert!(
                limiter
                    .acquire(Some(std::time::Duration::from_millis(45)))
                    .is_err()
            );
            assert!(started.elapsed() < std::time::Duration::from_millis(350));
            assert_eq!(limiter.pending_count(), 0);
            server.join().unwrap();
        }
    }
}
