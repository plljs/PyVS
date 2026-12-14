//! Explicit opt-in policy for bundled MemOS dependencies. Never starts processes.
use serde::{Deserialize, Serialize};

pub fn data_root() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("PoemAI")
        .join("memos-services")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemosLocalServicesSettings {
    pub erlang: bool,
    pub java: bool,
    pub neo4j: bool,
    pub postgres: bool,
    pub qdrant: bool,
    pub rabbitmq: bool,
    pub redis: bool,
}

impl MemosLocalServicesSettings {
    pub fn parse(value: Option<&serde_json::Value>) -> Result<Self, String> {
        let settings: Self = match value.filter(|value| !value.is_null()) {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|error| format!("memoryLocalServices: {error}"))?,
            None => Self::default(),
        };
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.neo4j && !self.java {
            return Err("启用 Neo4j 需要同时启用 Java；Java 不会单独启动服务。".into());
        }
        if self.rabbitmq && !self.erlang {
            return Err("启用 RabbitMQ 需要同时启用 Erlang；Erlang 不会单独启动服务。".into());
        }
        Ok(())
    }

    pub fn enabled(&self, name: &str) -> bool {
        match name {
            "erlang" => self.erlang,
            "java" => self.java,
            "neo4j" => self.neo4j && self.java,
            "postgres" => self.postgres,
            "qdrant" => self.qdrant,
            "rabbitmq" => self.rabbitmq && self.erlang,
            "redis" => self.redis,
            _ => false,
        }
    }

    pub fn selected_services(&self) -> Vec<&'static str> {
        ["redis", "postgres", "neo4j", "rabbitmq", "qdrant"]
            .into_iter()
            .filter(|name| self.enabled(name))
            .collect()
    }

    pub fn startup_services(&self, disabled_by_environment: bool) -> Vec<&'static str> {
        if disabled_by_environment || self.validate().is_err() {
            Vec::new()
        } else {
            self.selected_services()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_and_partial_settings_are_off_by_default() {
        assert!(
            MemosLocalServicesSettings::parse(None)
                .unwrap()
                .selected_services()
                .is_empty()
        );
        let settings =
            MemosLocalServicesSettings::parse(Some(&serde_json::json!({"postgres":true}))).unwrap();
        assert_eq!(settings.selected_services(), vec!["postgres"]);
        assert!(!settings.redis);
    }
    #[test]
    fn runtimes_are_not_standalone_daemons() {
        let settings = MemosLocalServicesSettings {
            java: true,
            erlang: true,
            ..Default::default()
        };
        assert!(settings.selected_services().is_empty());
    }
    #[test]
    fn service_prerequisites_are_enforced() {
        assert!(
            MemosLocalServicesSettings::parse(Some(&serde_json::json!({"neo4j":true}))).is_err()
        );
        assert!(
            MemosLocalServicesSettings::parse(Some(&serde_json::json!({"rabbitmq":true}))).is_err()
        );
        let settings = MemosLocalServicesSettings::parse(Some(
            &serde_json::json!({"neo4j":true,"java":true,"rabbitmq":true,"erlang":true}),
        ))
        .unwrap();
        assert_eq!(settings.selected_services(), vec!["neo4j", "rabbitmq"]);
    }
    #[test]
    fn invalid_types_and_unknown_keys_do_not_enable_services() {
        assert!(
            MemosLocalServicesSettings::parse(Some(&serde_json::json!({"redis":"true"}))).is_err()
        );
        assert!(
            MemosLocalServicesSettings::parse(Some(&serde_json::json!({"redsi":true}))).is_err()
        );
    }
    #[test]
    fn settings_roundtrip_without_changing_flags() {
        let settings = MemosLocalServicesSettings {
            redis: true,
            qdrant: true,
            ..Default::default()
        };
        assert_eq!(
            MemosLocalServicesSettings::parse(Some(&serde_json::to_value(&settings).unwrap()))
                .unwrap(),
            settings
        );
    }
    #[test]
    fn explicit_selection_and_environment_kill_switch_control_daemons() {
        let settings = MemosLocalServicesSettings {
            redis: true,
            ..Default::default()
        };
        assert_eq!(settings.startup_services(false), vec!["redis"]);
        assert!(settings.startup_services(true).is_empty());
        assert!(
            MemosLocalServicesSettings::default()
                .startup_services(false)
                .is_empty()
        );
    }
}
