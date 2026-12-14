//! Native graph configuration contracts; parsing does not establish isolation.
use crate::memos_vector_config::VectorDBConfigFactory;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
fn yes() -> bool {
    true
}
fn port() -> i64 {
    5432
}
fn neo_dim() -> i64 {
    768
}
fn polar_dim() -> i64 {
    1024
}
fn polar_connections() -> i64 {
    100
}
fn pg_connections() -> i64 {
    20
}
fn wait() -> i64 {
    30
}
fn schema() -> String {
    "memos".into()
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GraphUri {
    Single(String),
    Multiple(Vec<Value>),
}
#[derive(Clone)]
pub struct Neo4jConfig {
    pub uri: GraphUri,
    pub user: String,
    pub password: String,
    pub db_name: String,
    pub auto_create: bool,
    pub use_multi_db: bool,
    pub user_name: Option<String>,
    pub embedding_dimension: i64,
    /// Present only on the Community edition, whose vectors live outside Neo4j.
    pub vec_config: Option<VectorDBConfigFactory>,
}
impl Serialize for Neo4jConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut object = serde_json::Map::new();
        object.insert(
            "uri".into(),
            serde_json::to_value(&self.uri).map_err(serde::ser::Error::custom)?,
        );
        object.insert(
            "user".into(),
            serde_json::to_value(&self.user).map_err(serde::ser::Error::custom)?,
        );
        object.insert(
            "password".into(),
            serde_json::to_value(&self.password).map_err(serde::ser::Error::custom)?,
        );
        object.insert(
            "db_name".into(),
            serde_json::to_value(&self.db_name).map_err(serde::ser::Error::custom)?,
        );
        object.insert("auto_create".into(), serde_json::json!(self.auto_create));
        object.insert("use_multi_db".into(), serde_json::json!(self.use_multi_db));
        object.insert(
            "user_name".into(),
            serde_json::to_value(&self.user_name).map_err(serde::ser::Error::custom)?,
        );
        object.insert(
            "embedding_dimension".into(),
            serde_json::json!(self.embedding_dimension),
        );
        if let Some(vector) = &self.vec_config {
            object.insert("vec_config".into(), vector.to_value());
        }
        serde_json::Value::Object(object).serialize(serializer)
    }
}
impl Neo4jConfig {
    /// Return configured endpoints in declaration order, rejecting malformed
    /// failover entries before a runtime attempts network access.
    pub fn endpoints(&self) -> Result<Vec<&str>, String> {
        let values: Vec<&str> = match &self.uri {
            GraphUri::Single(value) => vec![value.as_str()],
            GraphUri::Multiple(values) => values
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .ok_or("Neo4j URI list entries must be strings")
                })
                .collect::<Result<_, _>>()?,
        };
        if values.is_empty() || values.iter().any(|value| value.trim().is_empty()) {
            return Err("Neo4j requires at least one URI".into());
        }
        Ok(values)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolarDBConfig {
    pub host: String,
    #[serde(default = "port")]
    pub port: i64,
    pub user: String,
    pub password: String,
    pub db_name: String,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub auto_create: bool,
    #[serde(default = "yes")]
    pub use_multi_db: bool,
    #[serde(default = "polar_dim")]
    pub embedding_dimension: i64,
    #[serde(default = "polar_connections")]
    pub maxconn: i64,
    #[serde(default = "wait")]
    pub connection_wait_timeout: i64,
    #[serde(default)]
    pub skip_connection_health_check: bool,
    #[serde(default = "yes")]
    pub warm_up_on_startup_by_full: bool,
    #[serde(default)]
    pub warm_up_on_startup_by_all: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostgresConfig {
    pub host: String,
    #[serde(default = "port")]
    pub port: i64,
    pub user: String,
    pub password: String,
    pub db_name: String,
    #[serde(default = "schema")]
    pub schema_name: String,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub use_multi_db: bool,
    #[serde(default = "neo_dim")]
    pub embedding_dimension: i64,
    #[serde(default = "pg_connections")]
    pub maxconn: i64,
}
#[derive(Clone)]
pub enum GraphDBConfigFactory {
    Neo4j(Neo4jConfig),
    Neo4jCommunity(Neo4jConfig, VectorDBConfigFactory),
    PolarDB(PolarDBConfig),
    Postgres(PostgresConfig),
}
impl GraphDBConfigFactory {
    /// Return Neo4j connection settings for both Neo4j editions.
    ///
    /// The community backend differs in vector-search configuration, but uses
    /// the same graph connection contract and tenant-scoped graph operations.
    pub fn neo4j_config(&self) -> Option<&Neo4jConfig> {
        match self {
            Self::Neo4j(config) | Self::Neo4jCommunity(config, _) => Some(config),
            Self::PolarDB(_) | Self::Postgres(_) => None,
        }
    }

    pub fn parse(value: &Value, directory: &Path) -> Result<Self, String> {
        let root = value.as_object().ok_or("graph factory must be an object")?;
        let backend = root
            .get("backend")
            .and_then(Value::as_str)
            .ok_or("missing graph backend")?;
        let mut config = root
            .get("config")
            .and_then(Value::as_object)
            .cloned()
            .ok_or("graph backend config must be an object")?;
        if config
            .remove("model_schema")
            .is_some_and(|v| !v.is_string())
        {
            return Err("graph model_schema must be a string".into());
        }
        match backend {
            "neo4j" | "neo4j-community" => {
                let vector = if backend == "neo4j-community" {
                    Some(VectorDBConfigFactory::parse(
                        &config
                            .remove("vec_config")
                            .ok_or("missing community vec_config")?,
                        directory,
                    )?)
                } else {
                    None
                };
                let mut parsed: Neo4jConfig = decode_neo4j_config(Value::Object(config))
                    .map_err(|_| "invalid Neo4j field, type or required value")?;
                parsed.vec_config = vector.clone();
                if parsed.db_name.trim().is_empty() || parsed.user.trim().is_empty() {
                    return Err("Neo4j database name and user are required".into());
                }
                if parsed.embedding_dimension <= 0 {
                    return Err("Neo4j embedding dimension must be positive".into());
                }
                parsed.endpoints()?;
                if !parsed.use_multi_db && parsed.user_name.as_ref().is_none_or(|v| v.is_empty()) {
                    return Err("single database mode requires user_name".into());
                }
                if let Some(vector) = vector {
                    if parsed.use_multi_db {
                        return Err("Neo4j community requires single database mode".into());
                    }
                    Ok(Self::Neo4jCommunity(parsed, vector))
                } else {
                    Ok(Self::Neo4j(parsed))
                }
            }
            "polardb" => {
                let parsed: PolarDBConfig = serde_json::from_value(Value::Object(config))
                    .map_err(|_| "invalid PolarDB field, type or required value")?;
                if parsed.db_name.is_empty()
                    || !(1..=3600).contains(&parsed.connection_wait_timeout)
                {
                    return Err("invalid PolarDB database or wait timeout".into());
                }
                Ok(Self::PolarDB(parsed))
            }
            "postgres" => {
                let parsed: PostgresConfig = serde_json::from_value(Value::Object(config))
                    .map_err(|_| "invalid Postgres field, type or required value")?;
                if parsed.db_name.is_empty()
                    || (!parsed.use_multi_db
                        && parsed.user_name.as_ref().is_none_or(|v| v.is_empty()))
                {
                    return Err("Postgres database and logical tenant identity required".into());
                }
                Ok(Self::Postgres(parsed))
            }
            _ => Err("unsupported graph backend".into()),
        }
    }
    pub fn to_value(&self) -> Value {
        match self {
            Self::Neo4j(config) => json!({"backend":"neo4j","config":config}),
            Self::Neo4jCommunity(config, vector) => json!({"backend":"neo4j-community","config":{
                "uri":config.uri,"user":config.user,"password":config.password,"db_name":config.db_name,
                "auto_create":config.auto_create,"use_multi_db":config.use_multi_db,"user_name":config.user_name,
                "embedding_dimension":config.embedding_dimension,"vec_config":vector.to_value()}}),
            Self::PolarDB(config) => json!({"backend":"polardb","config":config}),
            Self::Postgres(config) => json!({"backend":"postgres","config":config}),
        }
    }
}
fn decode_neo4j_config(value: Value) -> Result<Neo4jConfig, serde_json::Error> {
    let mut object = value.as_object().cloned().unwrap_or_default();
    object.remove("vec_config");
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Base {
        uri: GraphUri,
        user: String,
        password: String,
        db_name: String,
        #[serde(default)]
        auto_create: bool,
        #[serde(default = "yes")]
        use_multi_db: bool,
        #[serde(default)]
        user_name: Option<String>,
        #[serde(default = "neo_dim")]
        embedding_dimension: i64,
    }
    let base: Base = serde_json::from_value(Value::Object(object))?;
    Ok(Neo4jConfig {
        uri: base.uri,
        user: base.user,
        password: base.password,
        db_name: base.db_name,
        auto_create: base.auto_create,
        use_multi_db: base.use_multi_db,
        user_name: base.user_name,
        embedding_dimension: base.embedding_dimension,
        vec_config: None,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_graph_configs_defaults_tenant_constraints_and_roundtrip() {
        let directory = Path::new("D:/memos");
        for backend in ["neo4j", "neo4j-community", "polardb", "postgres"] {
            let mut config = json!({"user":"user","password":"secret","db_name":"memory"});
            if backend.starts_with("neo4j") {
                config["uri"] = json!(["bolt://localhost:7687"]);
            } else {
                config["host"] = json!("localhost");
            }
            if backend == "neo4j-community" || backend == "postgres" {
                config["use_multi_db"] = json!(false);
                config["user_name"] = json!("alice");
            }
            if backend == "neo4j-community" {
                config["vec_config"] =
                    json!({"backend":"qdrant","config":{"collection_name":"memories"}});
            }
            let parsed = GraphDBConfigFactory::parse(
                &json!({"backend":backend,"config":config,"ignored":true}),
                directory,
            )
            .unwrap();
            assert_eq!(
                GraphDBConfigFactory::parse(&parsed.to_value(), directory)
                    .unwrap()
                    .to_value(),
                parsed.to_value()
            );
        }
        let invalid = json!({"backend":"neo4j","config":{"uri":"bolt://localhost","user":"u","password":"secret","db_name":"memory","use_multi_db":false}});
        let error = GraphDBConfigFactory::parse(&invalid, directory)
            .err()
            .unwrap();
        assert!(!error.contains("secret"));
        let polar = json!({"backend":"polardb","config":{"host":"localhost","user":"u","password":"secret","db_name":"memory","connection_wait_timeout":0}});
        assert!(GraphDBConfigFactory::parse(&polar, directory).is_err());
        let empty_endpoints = json!({"backend":"neo4j","config":{"uri":[],"user":"u","password":"p","db_name":"memory"}});
        assert!(GraphDBConfigFactory::parse(&empty_endpoints, directory).is_err());
        let malformed_endpoint = json!({"backend":"neo4j","config":{"uri":["bolt://db",7],"user":"u","password":"p","db_name":"memory"}});
        assert!(GraphDBConfigFactory::parse(&malformed_endpoint, directory).is_err());
        let community = GraphDBConfigFactory::parse(
            &json!({"backend":"neo4j-community","config":{"uri":"bolt://db","user":"u","password":"p","db_name":"memory","use_multi_db":false,"user_name":"tenant","vec_config":{"backend":"qdrant","config":{"collection_name":"memories"}}}}),
            directory,
        ).unwrap();
        assert_eq!(
            community.neo4j_config().unwrap().endpoints().unwrap(),
            vec!["bolt://db"]
        );
        assert!(community.neo4j_config().unwrap().vec_config.is_some());
    }
}
