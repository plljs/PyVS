//! Native general/optimized MemOS scheduler configuration contracts.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSchedulerConfig {
    pub top_k: i64,
    pub enable_parallel_dispatch: bool,
    pub thread_pool_max_workers: i64,
    pub consume_interval_seconds: f64,
    pub consume_batch: i64,
    pub auth_config_path: Option<String>,
    pub use_redis_queue: bool,
    pub redis_config: serde_json::Map<String, Value>,
    pub max_internal_message_queue_size: i64,
    pub multi_task_running_timeout: i64,
    pub act_mem_update_interval: Option<i64>,
    pub context_window_size: Option<i64>,
    pub act_mem_dump_path: Option<String>,
    pub enable_activation_memory: bool,
    pub working_mem_monitor_capacity: i64,
    pub activation_mem_monitor_capacity: i64,
    pub enhance_batch_size: Option<i64>,
    pub enhance_retries: i64,
    pub db_path: Option<String>,
    pub db_url: Option<String>,
    pub enable_orm_persistence: bool,
}
impl Default for GeneralSchedulerConfig {
    fn default() -> Self {
        Self {
            top_k: 5,
            enable_parallel_dispatch: true,
            thread_pool_max_workers: 50,
            consume_interval_seconds: 0.01,
            consume_batch: 3,
            auth_config_path: None,
            use_redis_queue: false,
            redis_config: json!({"host":"localhost","port":6379,"db":0})
                .as_object()
                .unwrap()
                .clone(),
            max_internal_message_queue_size: 200,
            multi_task_running_timeout: 30,
            act_mem_update_interval: Some(300),
            context_window_size: Some(5),
            act_mem_dump_path: Some(
                "outputs/mem_scheduler/mem_cube_scheduler_test.kv_cache".into(),
            ),
            enable_activation_memory: false,
            working_mem_monitor_capacity: 30,
            activation_mem_monitor_capacity: 20,
            enhance_batch_size: Some(20),
            enhance_retries: 1,
            db_path: None,
            db_url: None,
            enable_orm_persistence: true,
        }
    }
}
#[derive(Clone)]
pub struct SchedulerConfigFactory {
    pub backend: String,
    pub config: GeneralSchedulerConfig,
}
impl SchedulerConfigFactory {
    pub fn parse(
        value: &Value,
        base_directory: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let mut root = value
            .as_object()
            .cloned()
            .ok_or("scheduler factory must be an object")?;
        if root.remove("model_schema").is_some_and(|v| !v.is_string()) {
            return Err("scheduler model_schema must be a string".into());
        }
        let backend = root
            .remove("backend")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or("missing scheduler backend")?;
        if !matches!(
            backend.as_str(),
            "general_scheduler" | "optimized_scheduler"
        ) {
            return Err("invalid scheduler backend".into());
        }
        let mut raw = root.remove("config").ok_or("missing scheduler config")?;
        if !root.is_empty() {
            return Err("unknown scheduler factory field".into());
        }
        let fields = raw
            .as_object()
            .ok_or("scheduler config must be an object")?;
        if fields.contains_key("config") && !fields.contains_key("use_redis_queue") {
            raw = fields["config"].clone();
        }
        let fields = raw
            .as_object_mut()
            .ok_or("nested scheduler config must be an object")?;
        if fields
            .remove("model_schema")
            .is_some_and(|v| !v.is_string())
        {
            return Err("scheduler model_schema must be a string".into());
        }
        fields.entry("use_redis_queue").or_insert(json!(
            environment
                .get("MEMSCHEDULER_USE_REDIS_QUEUE")
                .is_some_and(|v| v.to_lowercase() == "true")
        ));
        fields.entry("act_mem_dump_path").or_insert(json!(
            base_directory
                .join("outputs/mem_scheduler/mem_cube_scheduler_test.kv_cache")
                .to_string_lossy()
        ));
        let config: GeneralSchedulerConfig =
            serde_json::from_value(raw).map_err(|_| "invalid scheduler config field type")?;
        if config.thread_pool_max_workers <= 1
            || !config.consume_interval_seconds.is_finite()
            || config.consume_interval_seconds <= 0.0
            || config.consume_batch <= 0
            || config.enhance_retries < 0
        {
            return Err("scheduler worker, interval, batch or retry constraint failed".into());
        }
        Ok(Self { backend, config })
    }
    pub fn to_value(&self) -> Value {
        json!({"backend":self.backend,"config":self.config})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_scheduler_defaults_wrapper_env_and_constraints() {
        let base = Path::new("D:/memos");
        let mut env = BTreeMap::new();
        env.insert("MEMSCHEDULER_USE_REDIS_QUEUE".into(), "TRUE".into());
        for backend in ["general_scheduler", "optimized_scheduler"] {
            let config =
                SchedulerConfigFactory::parse(&json!({"backend":backend,"config":{}}), base, &env)
                    .unwrap();
            assert!(config.config.use_redis_queue);
            assert_eq!(config.config.thread_pool_max_workers, 50);
            assert_eq!(config.config.redis_config["port"], 6379);
            assert_eq!(
                SchedulerConfigFactory::parse(&config.to_value(), base, &env)
                    .unwrap()
                    .to_value(),
                config.to_value()
            );
        }
        let parsed=SchedulerConfigFactory::parse(&json!({"backend":"general_scheduler","config":{"config":{"use_redis_queue":false,"enhance_batch_size":null,"unknown":1}}}),base,&env).unwrap();
        assert!(!parsed.config.use_redis_queue);
        assert!(parsed.config.enhance_batch_size.is_none());
        for fields in [
            json!({"thread_pool_max_workers":1}),
            json!({"consume_interval_seconds":0}),
            json!({"consume_batch":0}),
            json!({"enhance_retries":-1}),
            json!({"consume_batch":"3"}),
            json!({"redis_config":null}),
        ] {
            assert!(
                SchedulerConfigFactory::parse(
                    &json!({"backend":"general_scheduler","config":fields}),
                    base,
                    &env
                )
                .is_err()
            );
        }
        assert!(
            SchedulerConfigFactory::parse(
                &json!({"backend":"general_scheduler","config":{},"extra":"secret"}),
                base,
                &env
            )
            .is_err()
        );
    }
}
