//! MemOS user-manager configuration contracts; not backend execution adapters.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SQLiteUserManagerConfig {
    pub user_id: String,
    pub db_path: Option<String>,
}
impl Default for SQLiteUserManagerConfig {
    fn default() -> Self {
        Self {
            user_id: "root".into(),
            db_path: None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteUserManagerConfig {
    pub user_id: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub password: String,
    pub database: String,
    pub charset: String,
}
impl Default for RemoteUserManagerConfig {
    fn default() -> Self {
        Self {
            user_id: "root".into(),
            host: "localhost".into(),
            port: 3306,
            username: "root".into(),
            password: String::new(),
            database: "memos_users".into(),
            charset: "utf8mb4".into(),
        }
    }
}
#[derive(Clone)]
pub enum UserManagerConfigFactory {
    SQLite(SQLiteUserManagerConfig),
    MySQL(RemoteUserManagerConfig),
    Redis(RemoteUserManagerConfig),
}
impl Default for UserManagerConfigFactory {
    fn default() -> Self {
        Self::SQLite(SQLiteUserManagerConfig::default())
    }
}
impl UserManagerConfigFactory {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let root = value
            .as_object()
            .ok_or("user manager factory must be an object")?;
        let backend = root
            .get("backend")
            .map(|value| {
                value
                    .as_str()
                    .ok_or("user manager backend must be a string")
            })
            .transpose()?
            .unwrap_or("sqlite");
        // Unlike BaseConfig, upstream's factory BaseModel ignores root extras.
        let mut config = root.get("config").cloned().unwrap_or_else(|| json!({}));
        let fields = config
            .as_object_mut()
            .ok_or("user manager config must be an object")?;
        if fields
            .remove("model_schema")
            .is_some_and(|schema| !schema.is_string())
        {
            return Err("user manager model_schema must be a string".into());
        }
        if backend == "redis" {
            fields.entry("port").or_insert(json!(6379));
        }
        let invalid = || "invalid user manager field, type or required value".to_owned();
        match backend {
            "sqlite" => serde_json::from_value(config)
                .map(Self::SQLite)
                .map_err(|_| invalid()),
            "mysql" => serde_json::from_value(config)
                .map(Self::MySQL)
                .map_err(|_| invalid()),
            "redis" => serde_json::from_value(config)
                .map(Self::Redis)
                .map_err(|_| invalid()),
            _ => Err("unsupported user manager backend".into()),
        }
    }
    pub fn backend(&self) -> &'static str {
        match self {
            Self::SQLite(_) => "sqlite",
            Self::MySQL(_) => "mysql",
            Self::Redis(_) => "redis",
        }
    }
    pub fn user_id(&self) -> &str {
        match self {
            Self::SQLite(config) => &config.user_id,
            Self::MySQL(config) | Self::Redis(config) => &config.user_id,
        }
    }
    pub fn to_value(&self) -> Value {
        let config = match self {
            Self::SQLite(config) => serde_json::to_value(config).unwrap(),
            Self::MySQL(config) | Self::Redis(config) => serde_json::to_value(config).unwrap(),
        };
        json!({"backend":self.backend(),"config":config})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_user_manager_config_defaults_types_and_roundtrip() {
        assert_eq!(
            UserManagerConfigFactory::parse(&json!({}))
                .unwrap()
                .to_value(),
            UserManagerConfigFactory::default().to_value()
        );
        for (backend, port) in [("sqlite", 0), ("mysql", 3306), ("redis", 6379)] {
            let parsed = UserManagerConfigFactory::parse(
                &json!({"backend":backend,"config":{},"ignored":true}),
            )
            .unwrap();
            let normalized = parsed.to_value();
            assert_eq!(parsed.user_id(), "root");
            if port != 0 {
                assert_eq!(normalized["config"]["port"], port);
                assert_eq!(normalized["config"]["database"], "memos_users");
            } else {
                assert!(normalized["config"]["db_path"].is_null());
            }
            assert_eq!(
                UserManagerConfigFactory::parse(&normalized)
                    .unwrap()
                    .to_value(),
                normalized
            );
        }
        let sqlite = UserManagerConfigFactory::parse(&json!({"config":{"user_id":"alice","db_path":"D:/data/users.sqlite","model_schema":"schema"}})).unwrap();
        assert_eq!(sqlite.user_id(), "alice");
        for invalid in [
            json!({"backend":"unknown"}),
            json!({"config":null}),
            json!({"config":{"extra":"secret"}}),
            json!({"backend":"redis","config":{"database":0}}),
            json!({"backend":"mysql","config":{"port":"bad","password":"secret"}}),
            json!({"config":{"model_schema":1}}),
        ] {
            let error = UserManagerConfigFactory::parse(&invalid)
                .err()
                .expect("invalid config accepted");
            assert!(!error.contains("secret"));
        }
    }
}
