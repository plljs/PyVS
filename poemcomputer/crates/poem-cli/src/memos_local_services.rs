//! Process-local configuration overlay for bundled MemOS services.
//! Credentials are read from the private runtime state and never persisted to user settings.
use serde_json::{Value, json};

pub fn apply_local_services_config(context: &mut crate::CliContext) {
    if std::env::var("POEMAI_LOCAL_SERVICES").ok().as_deref() == Some("0") {
        return;
    }
    if crate::memory::memory_mode(context).ok() != Some("memos") {
        return;
    }
    let Ok(policy) = poem_config::memos_local_services::MemosLocalServicesSettings::parse(
        context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryLocalServices"),
    ) else {
        return;
    };
    if policy.selected_services().is_empty() {
        return;
    }
    let root = poem_config::memos_local_services::data_root();
    let Ok(local) =
        poem_services::local_services::load_local_config(root.join("memos-local-config.json"))
    else {
        return;
    };
    apply_local_config(context, &policy, local);
}

fn apply_local_config(
    context: &mut crate::CliContext,
    policy: &poem_config::memos_local_services::MemosLocalServicesSettings,
    local: poem_services::local_services::LocalServiceConfig,
) {
    let mut services = local.services;
    services.retain(|name, entry| policy.enabled(name) && entry.healthy);
    let scheduler_enabled = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .and_then(|value| poem_config::memory_scheduler::MemorySchedulerSettings::parse(value).ok())
        .is_some_and(|settings| settings.enabled);
    let graph_backend = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryGraph")
        .and_then(|value| value.get("backend"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !scheduler_enabled {
        services.remove("redis");
        services.remove("rabbitmq");
    }
    if graph_backend != "postgres" {
        services.remove("postgres");
    }
    if !matches!(graph_backend.as_str(), "neo4j" | "neo4j-community") {
        services.remove("neo4j");
    }
    if !context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryVector")
        .is_some_and(|value| {
            value.is_object()
                && value
                    .get("backend")
                    .and_then(Value::as_str)
                    .unwrap_or("qdrant")
                    == "qdrant"
        })
    {
        services.remove("qdrant");
    }
    // An explicit remote endpoint remains authoritative over a local runtime.
    for (name, pointer) in [
        (
            "redis",
            "/memoryScheduler/transport/config/redis_config/host",
        ),
        ("postgres", "/memoryGraph/config/host"),
        ("neo4j", "/memoryGraph/config/uri"),
        ("qdrant", "/memoryVector/endpoint"),
        ("rabbitmq", "/memorySchedulerAuth/rabbitmq/host_name"),
    ] {
        let fields: Vec<_> = pointer.trim_start_matches('/').split('/').collect();
        let mut value = context.runtime_config.project.legacy_extra.get(fields[0]);
        for field in &fields[1..] {
            value = value.and_then(|value| value.get(*field));
        }
        if value
            .and_then(Value::as_str)
            .is_some_and(|host| !is_local_address(host))
        {
            services.remove(name);
        }
    }
    // Probe only services actually used by this query's configured backends.
    services.retain(|_, entry| {
        poem_services::local_services::is_live_loopback_endpoint(&entry.host, entry.port)
    });
    if scheduler_enabled && let Some(redis) = services.get("redis") {
        let mut scheduler = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryScheduler")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(
                || json!({"enabled":true,"transport":{"backend":"general_scheduler","config":{}}}),
            );
        let transport = scheduler
            .get_mut("transport")
            .and_then(Value::as_object_mut);
        if transport.is_none() {
            scheduler["transport"] = json!({"backend":"general_scheduler","config":{}});
        }
        let config = scheduler["transport"]
            .get_mut("config")
            .and_then(Value::as_object_mut);
        if config.is_none() {
            scheduler["transport"]["config"] = json!({});
        }
        // Opting into a daemon never enables the scheduler itself.
        scheduler["transport"]["config"]["use_redis_queue"] = json!(true);
        scheduler["transport"]["config"]["redis_config"]["host"] = json!(redis.host);
        scheduler["transport"]["config"]["redis_config"]["port"] = json!(redis.port);
        scheduler["transport"]["config"]["redis_config"]["password"] = json!(redis.password);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryScheduler".into(), scheduler);
    }
    if graph_backend == "postgres"
        && let Some(postgres) = services.get("postgres")
    {
        let mut graph_config = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryGraph")
            .and_then(|v| v.get("config"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        for (key, value) in [
            ("host", json!(postgres.host)),
            ("port", json!(postgres.port)),
            (
                "user",
                json!(postgres.username.as_deref().unwrap_or("poemai")),
            ),
            ("password", json!(postgres.password)),
            (
                "db_name",
                // initdb creates the `postgres` maintenance database; the
                // bundled supervisor does not create an extra database.
                // Keep the adapter default aligned with that runtime.
                json!(postgres.database.as_deref().unwrap_or("postgres")),
            ),
            ("user_name", json!(principal(context))),
            ("use_multi_db", json!(false)),
        ] {
            graph_config[key] = value;
        }
        context.runtime_config.project.legacy_extra.insert(
            "memoryGraph".into(),
            json!({"backend":"postgres","config":graph_config}),
        );
    } else if matches!(graph_backend.as_str(), "neo4j" | "neo4j-community")
        && let Some(neo4j) = services.get("neo4j")
    {
        let old = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryGraph")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut graph_config = old.get("config").cloned().unwrap_or_else(|| json!({}));
        // The native MemOS Neo4j adapter speaks the HTTP transactional API.
        // Keep the HTTP listener here; the separately allocated Bolt port is
        // for external Neo4j drivers and is not consumed by this adapter.
        graph_config["uri"] = json!(format!("http://{}:{}", neo4j.host, neo4j.port));
        graph_config["user"] = json!(
            graph_config
                .get("user")
                .and_then(Value::as_str)
                .unwrap_or("neo4j")
        );
        graph_config["password"] = json!(neo4j.password);
        graph_config["db_name"] = json!(
            graph_config
                .get("db_name")
                .and_then(Value::as_str)
                .unwrap_or("neo4j")
        );
        graph_config["use_multi_db"] = json!(false);
        graph_config["user_name"] = json!(principal(context));
        let community = old.get("backend").and_then(Value::as_str) == Some("neo4j-community");
        let mut graph = json!({"backend":if community {"neo4j-community"} else {"neo4j"},"config":graph_config});
        if community {
            if let Some(vector) = old.pointer("/config/vec_config") {
                graph["config"]["vec_config"] = vector.clone();
            }
        }
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryGraph".into(), graph);
    }
    if scheduler_enabled && let Some(rabbit) = services.get("rabbitmq") {
        let auth = context
            .runtime_config
            .project
            .legacy_extra
            .entry("memorySchedulerAuth".into())
            .or_insert_with(|| json!({}));
        if !auth.is_object() {
            *auth = json!({});
        }
        auth["rabbitmq"] = json!({"host_name":rabbit.host,"port":rabbit.port,"user_name":rabbit.username.as_deref().unwrap_or("poemai"),"password":rabbit.password,"virtual_host":"/","erase_on_connect":false,"exchange_name":"memos-fanout","exchange_type":"fanout"});
    }
    if let Some(qdrant) = services.get("qdrant").filter(|item| item.healthy) {
        if let Some(vector) = context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryVector")
        {
            if vector
                .get("backend")
                .and_then(Value::as_str)
                .unwrap_or("qdrant")
                == "qdrant"
            {
                vector["endpoint"] = json!(format!("http://{}:{}", qdrant.host, qdrant.port));
                vector["apiKey"] = Value::Null;
            }
        }
    }
}

fn is_local_address(value: &str) -> bool {
    if value.is_empty() || matches!(value, "localhost" | "127.0.0.1" | "::1") {
        return true;
    }
    url::Url::parse(value)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1"))
}

fn principal(context: &crate::CliContext) -> &str {
    context
        .config
        .get("userId")
        .or_else(|| context.config.get("accountId"))
        .map(String::as_str)
        .unwrap_or("root")
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::memos_local_services::MemosLocalServicesSettings;

    fn local(port: u16, healthy: bool) -> poem_services::local_services::LocalServiceConfig {
        serde_json::from_value(json!({"instance_id":"test","services":{
            "redis":{"host":"127.0.0.1","port":port,"healthy":healthy},
            "postgres":{"host":"127.0.0.1","port":port,"healthy":healthy},
            "qdrant":{"host":"127.0.0.1","port":port,"healthy":healthy}
        }}))
        .unwrap()
    }

    #[test]
    fn disabled_policy_does_not_consume_old_runtime_publications() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut context = crate::CliContext::snapshot();
        context.runtime_config.project.legacy_extra.clear();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryScheduler".into(), json!({"enabled":true}));
        let original = context.runtime_config.project.legacy_extra.clone();
        apply_local_config(
            &mut context,
            &MemosLocalServicesSettings::default(),
            local(listener.local_addr().unwrap().port(), true),
        );
        assert_eq!(context.runtime_config.project.legacy_extra, original);
    }

    #[test]
    fn local_services_preserve_remote_backends_and_disabled_scheduler() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut context = crate::CliContext::snapshot();
        context.runtime_config.project.legacy_extra.clear();
        for (key, value) in [
            ("memoryScheduler", json!({"enabled":false})),
            (
                "memoryGraph",
                json!({"backend":"postgres","config":{"host":"db.example"}}),
            ),
            (
                "memoryVector",
                json!({"backend":"qdrant","endpoint":"https://vector.example","collection":"keep"}),
            ),
        ] {
            context
                .runtime_config
                .project
                .legacy_extra
                .insert(key.into(), value);
        }
        let original = context.runtime_config.project.legacy_extra.clone();
        let policy = MemosLocalServicesSettings {
            redis: true,
            postgres: true,
            qdrant: true,
            ..Default::default()
        };
        apply_local_config(
            &mut context,
            &policy,
            local(listener.local_addr().unwrap().port(), true),
        );
        assert_eq!(context.runtime_config.project.legacy_extra, original);
    }

    #[test]
    fn qdrant_overlay_requires_selected_live_service_and_preserves_vector_shape() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut context = crate::CliContext::snapshot();
        context.runtime_config.project.legacy_extra.clear();
        context.runtime_config.project.legacy_extra.insert("memoryVector".into(),json!({"backend":"qdrant","endpoint":"http://localhost:6333","collection":"keep","dimensions":64}));
        let policy = MemosLocalServicesSettings {
            qdrant: true,
            ..Default::default()
        };
        apply_local_config(&mut context, &policy, local(port, false));
        assert_eq!(
            context.runtime_config.project.legacy_extra["memoryVector"]["endpoint"],
            "http://localhost:6333"
        );
        apply_local_config(&mut context, &policy, local(port, true));
        let vector = &context.runtime_config.project.legacy_extra["memoryVector"];
        assert_eq!(vector["endpoint"], format!("http://127.0.0.1:{port}"));
        assert_eq!(vector["collection"], "keep");
        assert_eq!(vector["dimensions"], 64);
    }
}
