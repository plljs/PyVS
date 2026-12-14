//! Native configuration semantics for MemOS LLMRateLimitConfig; no Redis execution yet.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QpsLimitRule {
    #[serde(skip_serializing)]
    pub model_schema: String,
    pub enabled: bool,
    pub qps: f64,
    pub burst: i64,
    pub max_wait_seconds: f64,
    pub queue_capacity: i64,
    pub wait_jitter_seconds: f64,
    pub retry_attempts: i64,
    pub retry_initial_delay: f64,
    pub retry_max_delay: f64,
}
impl Default for QpsLimitRule {
    fn default() -> Self {
        Self {
            model_schema: "memos.configs.llm_rate_limit.QPSLimitRule".into(),
            enabled: true,
            qps: 5.,
            burst: 2,
            max_wait_seconds: 30.,
            queue_capacity: 16,
            wait_jitter_seconds: 0.01,
            retry_attempts: 1,
            retry_initial_delay: 1.,
            retry_max_delay: 8.,
        }
    }
}
impl QpsLimitRule {
    pub fn validate(&self) -> Result<(), String> {
        let bounded = |value: f64, min: f64, max: f64, exclusive: bool| {
            value.is_finite() && value <= max && if exclusive { value > min } else { value >= min }
        };
        if !bounded(self.qps, 0.001, 1e6, false)
            || !(1..=1_000_000).contains(&self.burst)
            || !bounded(self.max_wait_seconds, 0., 3600., true)
            || !(1..=100_000).contains(&self.queue_capacity)
            || !bounded(self.wait_jitter_seconds, 0., 1., false)
            || !(0..=10).contains(&self.retry_attempts)
            || !bounded(self.retry_initial_delay, 0., 300., true)
            || !bounded(self.retry_max_delay, 0., 300., true)
        {
            return Err("invalid QPS policy bounds".into());
        }
        if self.retry_initial_delay > self.retry_max_delay {
            return Err("retry_initial_delay must not exceed retry_max_delay".into());
        }
        if (1e6 / self.qps).ceil() * self.burst as f64 > 1e12 {
            return Err("burst recovery horizon exceeds 1000000 seconds".into());
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RateFields {
    rules: BTreeMap<String, serde_json::Map<String, Value>>,
    redis_host: Option<String>,
    redis_port: i64,
    redis_db: i64,
    redis_username: Option<String>,
    redis_password: Option<String>,
    redis_ssl: bool,
    redis_socket_timeout: f64,
    key_prefix: String,
    failure_mode: String,
}
impl Default for RateFields {
    fn default() -> Self {
        Self {
            rules: BTreeMap::from([("gpt-4o-mini".into(), Default::default())]),
            redis_host: None,
            redis_port: 6379,
            redis_db: 0,
            redis_username: None,
            redis_password: None,
            redis_ssl: false,
            redis_socket_timeout: 0.5,
            key_prefix: "memos:llm:gcra".into(),
            failure_mode: "closed".into(),
        }
    }
}
#[derive(Clone)]
pub struct LlmRateLimitConfig {
    pub rule: QpsLimitRule,
    fields: RateFields,
}
const RULE_FIELDS: &[&str] = &[
    "enabled",
    "qps",
    "burst",
    "max_wait_seconds",
    "queue_capacity",
    "wait_jitter_seconds",
    "retry_attempts",
    "retry_initial_delay",
    "retry_max_delay",
    "model_schema",
];
impl LlmRateLimitConfig {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let mut fields = value
            .as_object()
            .cloned()
            .ok_or("rate_limit must be a configuration object")?;
        let mut rule = serde_json::Map::new();
        for key in RULE_FIELDS {
            if let Some(value) = fields.remove(*key) {
                rule.insert((*key).into(), value);
            }
        }
        rule.entry("enabled").or_insert(json!(false));
        let mut rule: QpsLimitRule = serde_json::from_value(Value::Object(rule))
            .map_err(|_| "invalid QPS configuration field or type")?;
        rule.model_schema = "memos.configs.llm_rate_limit.LLMRateLimitConfig".into();
        rule.validate()?;
        let fields: RateFields = serde_json::from_value(Value::Object(fields))
            .map_err(|_| "invalid rate limit configuration field or type")?;
        if fields.redis_host.as_ref().is_some_and(String::is_empty)
            || !(1..=65535).contains(&fields.redis_port)
            || fields.redis_db < 0
            || !fields.redis_socket_timeout.is_finite()
            || fields.redis_socket_timeout <= 0.
            || fields.redis_socket_timeout > 30.
            || fields.key_prefix.is_empty()
            || fields.key_prefix.chars().count() > 128
            || fields.key_prefix.trim().is_empty()
            || fields.key_prefix.contains(['{', '}'])
            || !matches!(fields.failure_mode.as_str(), "closed" | "open")
        {
            return Err("invalid Redis rate limit settings".into());
        }
        let result = Self { rule, fields };
        for (model, overrides) in &result.fields.rules {
            if model.trim().is_empty()
                || model == "*"
                || overrides.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "qps" | "burst" | "max_wait_seconds" | "queue_capacity" | "retry_attempts"
                    )
                })
            {
                return Err("rules require explicit model names and supported overrides".into());
            }
            result.merged_rule(overrides)?.validate()?;
        }
        Ok(result)
    }
    fn merged_rule(
        &self,
        overrides: &serde_json::Map<String, Value>,
    ) -> Result<QpsLimitRule, String> {
        let mut base =
            serde_json::to_value(&self.rule).map_err(|_| "cannot serialize QPS policy")?;
        for (key, value) in overrides {
            base[key] = value.clone();
        }
        serde_json::from_value(base).map_err(|_| "invalid model QPS override type".into())
    }
    pub fn rule_for(&self, model: &str) -> Result<Option<QpsLimitRule>, String> {
        if !self.rule.enabled {
            return Ok(None);
        }
        self.fields
            .rules
            .get(model)
            .map(|rule| self.merged_rule(rule))
            .transpose()
    }
    pub fn to_value(&self) -> Value {
        let mut rule = serde_json::to_value(&self.rule).unwrap();
        let fields = serde_json::to_value(&self.fields).unwrap();
        rule.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        rule
    }
    pub fn load(overrides: &Value, environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let explicit = overrides
            .as_object()
            .ok_or("rate_limit must be a configuration object")?;
        for key in environment.keys() {
            if key.starts_with("MEMOS_LLM_RATE_LIMIT_")
                && !matches!(
                    key.as_str(),
                    "MEMOS_LLM_RATE_LIMIT_ENABLED" | "MEMOS_LLM_RATE_LIMIT_RULES"
                )
            {
                return Err(format!(
                    "unsupported LLM rate limit environment setting: {key}"
                ));
            }
        }
        let mut values = serde_json::Map::new();
        for name in [
            "host", "port", "db", "username", "password", "ssl", "enabled", "rules",
        ] {
            let (env, field) = if matches!(name, "enabled" | "rules") {
                (
                    format!("MEMOS_LLM_RATE_LIMIT_{}", name.to_uppercase()),
                    name.to_string(),
                )
            } else {
                (
                    format!("MEMSCHEDULER_REDIS_{}", name.to_uppercase()),
                    format!("redis_{name}"),
                )
            };
            if explicit.contains_key(&field) {
                continue;
            }
            let Some(raw) = environment.get(&env) else {
                continue;
            };
            if raw.is_empty() && !matches!(name, "enabled" | "rules") {
                continue;
            }
            let error = || format!("invalid LLM rate limit environment setting: {field}");
            let value = match name {
                "enabled" | "ssl" => json!(match raw.to_ascii_lowercase().as_str() {
                    "1" | "true" | "t" | "yes" | "y" | "on" => true,
                    "0" | "false" | "f" | "no" | "n" | "off" => false,
                    _ => return Err(error()),
                }),
                "port" | "db" => json!(raw.parse::<i64>().map_err(|_| error())?),
                "rules" => serde_json::from_str(raw).map_err(|_| error())?,
                _ => json!(raw),
            };
            values.insert(field, value);
        }
        values.extend(explicit.clone());
        Self::parse(&Value::Object(values))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn policies_validate_ranges_overrides_and_environment_precedence() {
        assert!(
            LlmRateLimitConfig::parse(&json!({}))
                .unwrap()
                .rule_for("gpt-4o-mini")
                .unwrap()
                .is_none()
        );
        let policy = LlmRateLimitConfig::parse(
            &json!({"enabled":true,"rules":{"model":{"qps":10,"burst":4}}}),
        )
        .unwrap();
        let rule = policy.rule_for("model").unwrap().unwrap();
        assert_eq!(rule.qps, 10.);
        assert_eq!(rule.burst, 4);
        assert!(policy.rule_for("other").unwrap().is_none());
        for bad in [
            json!({"qps":0}),
            json!({"qps":"5"}),
            json!({"burst":0}),
            json!({"retry_initial_delay":9,"retry_max_delay":8}),
            json!({"redis_port":65536}),
            json!({"key_prefix":"{quota}"}),
            json!({"rules":{"*":{}}}),
            json!({"rules":{"model":{"enabled":false}}}),
            json!({"unknown":1}),
        ] {
            assert!(LlmRateLimitConfig::parse(&bad).is_err(), "accepted {bad}");
        }
        let env = BTreeMap::from([
            ("MEMOS_LLM_RATE_LIMIT_ENABLED".into(), "true".into()),
            (
                "MEMOS_LLM_RATE_LIMIT_RULES".into(),
                "{\"model\":{\"qps\":2}}".into(),
            ),
            ("MEMSCHEDULER_REDIS_PORT".into(), "6380".into()),
        ]);
        let loaded =
            LlmRateLimitConfig::load(&json!({"enabled":false,"redis_port":6379}), &env).unwrap();
        assert!(!loaded.rule.enabled);
        assert_eq!(loaded.to_value()["redis_port"], 6379);
        let mut unknown = env;
        unknown.insert("MEMOS_LLM_RATE_LIMIT_SECRET".into(), "do not print".into());
        let error = LlmRateLimitConfig::load(&json!({}), &unknown)
            .err()
            .unwrap();
        assert!(!error.contains("do not print"));
    }
}
