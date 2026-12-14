//! MemOS scheduler WebLog AMQP binding; queue transport remains separately configured.
use crate::CliContext;
use poem_api::memos_rabbitmq::{Config, Publisher};
use poem_i18n::t;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, OnceLock},
    time::Duration,
};
static PUBLISHERS: OnceLock<Mutex<HashMap<String, Publisher>>> = OnceLock::new();
pub fn configured(context: &CliContext) -> Result<Option<Publisher>, String> {
    let environment: BTreeMap<String, String> = std::env::vars().collect();
    let enable = environment
        .get("MEMOS_ENABLE_RABBITMQ")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if !enable
        && (environment
            .get("CI")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
            || environment.contains_key("PYTEST_CURRENT_TEST"))
    {
        return Ok(None);
    }
    let extra = &context.runtime_config.project.legacy_extra;
    let auth = if let Some(value) = extra
        .get("memorySchedulerAuth")
        .or_else(|| extra.get("memoryScheduler").and_then(|v| v.get("auth")))
    {
        poem_config::memos_scheduler_auth::AuthConfig::parse(value)?
    } else if environment
        .keys()
        .any(|k| k.starts_with("MEMSCHEDULER_RABBITMQ_"))
    {
        poem_config::memos_scheduler_auth::AuthConfig {
            rabbitmq: Some(
                poem_config::memos_scheduler_auth::RabbitMQConfig::from_environment(&environment)?,
            ),
            ..Default::default()
        }
    } else {
        return Ok(None);
    };
    let Some(mut config) = auth.rabbitmq else {
        return Ok(None);
    };
    for (key, target) in [
        (
            "MEMSCHEDULER_RABBITMQ_EXCHANGE_NAME",
            &mut config.exchange_name,
        ),
        (
            "MEMSCHEDULER_RABBITMQ_EXCHANGE_TYPE",
            &mut config.exchange_type,
        ),
    ] {
        if let Some(value) = environment.get(key).filter(|v| !v.is_empty()) {
            *target = value.clone();
        }
    }
    let playground = environment
        .get("MEMSCHEDULER_RABBITMQ_PLAYGROUND_CHAT_EXCHANGE_NAME")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|name| {
            (
                name.to_owned(),
                environment
                    .get("MEMSCHEDULER_RABBITMQ_PLAYGROUND_CHAT_EXCHANGE_TYPE")
                    .map(|v| v.trim())
                    .filter(|v| !v.is_empty())
                    .unwrap_or("fanout")
                    .to_owned(),
            )
        });
    // Include policy/proxy environment in the cache identity so reconfiguration
    // cannot reuse a connection created under an older permission boundary.
    use sha2::{Digest, Sha256};
    let key = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                serde_json::to_value(&config).map_err(|_| "AMQP config serialization failed")?,
                playground,
                context.workspace_root,
                context.runtime_config.project.sandbox,
                context.timeout.as_millis(),
                [
                    environment.get("HTTP_PROXY"),
                    environment.get("HTTPS_PROXY"),
                    environment.get("ALL_PROXY"),
                    environment.get("NO_PROXY")
                ]
            ]))
            .map_err(|_| "AMQP cache identity failed")?
        )
    );
    let registry = PUBLISHERS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut registry = registry.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(publisher) = registry.get(&key) {
        return Ok(Some(publisher.clone()));
    }
    let publisher = Publisher::new(
        Config {
            host: config.host_name,
            port: u16::try_from(config.port).map_err(|_| "invalid AMQP port")?,
            username: config.user_name,
            password: config.password,
            virtual_host: config.virtual_host,
            exchange: config.exchange_name,
            exchange_type: config.exchange_type,
            playground_exchange: playground,
            queue: "memos-scheduler".into(),
            heartbeat: 60,
            timeout: context.timeout.min(Duration::from_secs(30)),
            retry_delay: Duration::from_secs(5),
        },
        crate::runtime::model_api_network_guard(context),
    )?;
    if registry.len() >= 64 {
        if let Some(old) = registry.keys().next().cloned() {
            registry.remove(&old);
        }
    }
    registry.insert(key, publisher.clone());
    Ok(Some(publisher))
}
pub fn publish_logs(publisher: &Publisher, events: &[Value], api_path: Option<&str>) {
    for event in events {
        let mut event = event.clone();
        if event
            .get("api_path")
            .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
        {
            if let Some(path) = api_path {
                event["api_path"] = json!(path);
            }
        }
        match publisher.publish(event) {
            Ok(poem_api::memos_rabbitmq::PublishOutcome::Confirmed) => {}
            Ok(outcome) => tracing::debug!(?outcome, "{}", t("cli.log.amqpEventBuffered")),
            Err(error) => tracing::warn!(%error,"{}", t("cli.log.amqpEventRejected")),
        }
    }
}
