use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemosBackend {
    LocalSqlite,
    Qdrant,
    Milvus,
    Neo4j,
    Neo4jCommunity,
    PolarDb,
    Postgres,
    Nebula,
    Redis,
    RabbitMq,
    Vllm,
    Lora,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendSupport {
    Native,
    HttpAdapter,
    ProtocolOnly,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendCapability {
    pub backend: MemosBackend,
    pub support: BackendSupport,
    pub requires_external_service: bool,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendCapabilityError {
    Unsupported {
        backend: MemosBackend,
        reason: String,
    },
    InvalidEndpoint(String),
}

impl Display for BackendCapabilityError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported { backend, reason } => {
                write!(f, "backend {:?} unsupported: {}", backend, reason)
            }
            Self::InvalidEndpoint(reason) => write!(f, "invalid backend endpoint: {}", reason),
        }
    }
}

impl std::error::Error for BackendCapabilityError {}

pub fn capability(backend: MemosBackend) -> BackendCapability {
    let (support, external, notes) = match backend {
        MemosBackend::LocalSqlite => (
            BackendSupport::Native,
            false,
            "shared MemoryEntry SQLite storage",
        ),
        MemosBackend::Qdrant | MemosBackend::Milvus => (
            BackendSupport::HttpAdapter,
            true,
            "HTTP adapter requires explicit external service acceptance",
        ),
        // The native adapters use Neo4j's transactional HTTP query API and
        // implement tenant-scoped CRUD, graph traversal and vector search.
        // They still require an external Neo4j service, but are executable.
        MemosBackend::Neo4j | MemosBackend::Neo4jCommunity => (
            BackendSupport::HttpAdapter,
            true,
            "Neo4j transactional HTTP adapter with tenant-scoped graph and vector operations",
        ),
        MemosBackend::Postgres => (
            BackendSupport::Native,
            true,
            "native sqlx PostgreSQL + pgvector scoped CRUD, traversal, vectors, transactional import, source-guarded organization, persistent plans/receipts and transactional scheduler outbox; Cube/MOS binding and durable partition/summary optimizer with periodic scheduling; real PostgreSQL 18.6 + pgvector 0.8.1 lifecycle acceptance exercised; complete upstream behavior and failure-recovery acceptance remain",
        ),
        MemosBackend::PolarDb => (
            BackendSupport::Native,
            true,
            "native sqlx PolarDB AGE scoped CRUD, traversal, vector/fulltext retrieval, snapshots, deletion batches and Cube binding; durable organization and partition/summary optimization with periodic scheduling and cancellation fences; real AGE SQL/DDL and concurrency acceptance not exercised; shared knowledgebase authorization and full upstream parity remain incomplete",
        ),
        MemosBackend::Nebula => (
            BackendSupport::Unsupported,
            true,
            "graph backend factory is not bound for this provider",
        ),
        MemosBackend::Redis => (
            BackendSupport::Native,
            true,
            "native guarded RESP Streams with scoped task status, fenced ACK/failure, delayed exponential retries and business task aggregation bound to Durable queue and MosFacade; standalone Redis 6.2+; Redis 8.0.5 Lua/Streams/AOF acceptance exercised; cluster and broader version acceptance remain",
        ),
        MemosBackend::RabbitMq => (
            BackendSupport::Native,
            true,
            "native guarded AMQP 0-9-1 scheduler WebLog publisher with durable topology, mandatory returns, broker confirms, bounded reconnect cache and playground routing; real RabbitMQ 4.0.5 single-instance publishing/consumption/reconnect acceptance exercised; not a durable task scheduler queue",
        ),
        MemosBackend::Vllm => (
            BackendSupport::HttpAdapter,
            true,
            "HTTP generation and prefill are bound; local tensor/GPU cache is not supplied",
        ),
        MemosBackend::Lora => (
            BackendSupport::Unsupported,
            true,
            "LoRA execution is not bound; upstream parametric memory is also a placeholder",
        ),
    };
    BackendCapability {
        backend,
        support,
        requires_external_service: external,
        notes: notes.into(),
    }
}

pub fn require_supported(
    backend: MemosBackend,
    endpoint: Option<&str>,
) -> Result<BackendCapability, BackendCapabilityError> {
    if let Some(endpoint) = endpoint {
        let endpoint = endpoint.trim();
        let parsed = Url::parse(endpoint);
        let valid_scheme = parsed.as_ref().is_ok_and(|url| match backend {
            MemosBackend::Redis => matches!(url.scheme(), "redis" | "rediss"),
            MemosBackend::RabbitMq => matches!(url.scheme(), "amqp" | "amqps"),
            MemosBackend::Postgres | MemosBackend::PolarDb => {
                matches!(url.scheme(), "postgres" | "postgresql")
            }
            _ => matches!(url.scheme(), "http" | "https"),
        });
        if endpoint.is_empty()
            || parsed.is_err()
            || !valid_scheme
            || parsed.as_ref().ok().and_then(Url::host_str).is_none()
            || parsed.as_ref().is_ok_and(|url| {
                !url.username().is_empty()
                    || url.password().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
            })
        {
            return Err(BackendCapabilityError::InvalidEndpoint(endpoint.into()));
        }
    }
    let value = capability(backend);
    match value.support {
        BackendSupport::Unsupported => Err(BackendCapabilityError::Unsupported {
            backend,
            reason: value.notes.clone(),
        }),
        _ => Ok(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capability_matrix_is_explicit() {
        assert_eq!(
            capability(MemosBackend::LocalSqlite).support,
            BackendSupport::Native
        );
        assert_eq!(
            capability(MemosBackend::Qdrant).support,
            BackendSupport::HttpAdapter
        );
        assert_eq!(
            capability(MemosBackend::Neo4j).support,
            BackendSupport::HttpAdapter
        );
        assert!(require_supported(MemosBackend::Neo4j, Some("http://127.0.0.1:7474")).is_ok());
        assert_eq!(
            capability(MemosBackend::Redis).support,
            BackendSupport::Native
        );
        assert!(capability(MemosBackend::Redis).requires_external_service);
        assert!(require_supported(MemosBackend::Redis, Some("redis://localhost:6379")).is_ok());
        assert!(require_supported(MemosBackend::Redis, Some("http://localhost:6379")).is_err());
        assert_eq!(
            capability(MemosBackend::RabbitMq).support,
            BackendSupport::Native
        );
        assert!(capability(MemosBackend::RabbitMq).requires_external_service);
        assert!(require_supported(MemosBackend::RabbitMq, Some("amqp://localhost:5672")).is_ok());
        assert!(require_supported(MemosBackend::RabbitMq, Some("amqps://localhost:5671")).is_ok());
        assert_eq!(
            capability(MemosBackend::Vllm).support,
            BackendSupport::HttpAdapter
        );
    }
    #[test]
    fn unsupported_and_invalid_endpoints_fail_explicitly() {
        assert_eq!(
            capability(MemosBackend::PolarDb).support,
            BackendSupport::Native
        );
        assert!(capability(MemosBackend::PolarDb).requires_external_service);
        assert!(
            require_supported(
                MemosBackend::PolarDb,
                Some("postgresql://localhost:5432/memos")
            )
            .is_ok()
        );
        assert!(require_supported(MemosBackend::PolarDb, Some("http://localhost:5432")).is_err());
        assert!(
            require_supported(
                MemosBackend::PolarDb,
                Some("postgresql://user:secret@localhost/memos")
            )
            .is_err()
        );
        assert!(matches!(
            require_supported(MemosBackend::Nebula, None),
            Err(BackendCapabilityError::Unsupported { .. })
        ));
        assert!(matches!(
            require_supported(MemosBackend::RabbitMq, Some("http://rabbitmq")),
            Err(BackendCapabilityError::InvalidEndpoint(_))
        ));
        assert!(matches!(
            require_supported(MemosBackend::Qdrant, Some("redis://bad")),
            Err(BackendCapabilityError::InvalidEndpoint(_))
        ));
        assert!(require_supported(MemosBackend::Qdrant, Some("http://127.0.0.1:6333")).is_ok());
        assert!(require_supported(MemosBackend::Neo4j, Some("http://")).is_err());
        assert!(
            require_supported(MemosBackend::Neo4j, Some("http://user@127.0.0.1:7474")).is_err()
        );
    }
}
