//! Isolated Windows-local MemOS service supervisor.
//!
//! This module deliberately does not register Windows services or touch global
//! environment variables. Each PoemAI instance owns its child processes,
//! loopback ports, credentials and data directory.

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

/// Bound stale-state probing to loopback only; never dial a configured remote host.
pub fn is_live_loopback_endpoint(host: &str, port: u16) -> bool {
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") || port == 0 {
        return false;
    }
    let address = std::net::SocketAddr::new(
        if host == "::1" {
            std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
        } else {
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        },
        port,
    );
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(80)).is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalService {
    Redis,
    RabbitMq,
    Postgres,
    Neo4j,
    Qdrant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceEndpoint {
    pub host: String,
    pub port: u16,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalServiceConfig {
    pub instance_id: String,
    pub services: BTreeMap<String, LocalServiceConfigEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalServiceConfigEntry {
    pub host: String,
    pub port: u16,
    pub healthy: bool,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub bolt_port: Option<u16>,
}

/// Load the private runtime configuration emitted by the local service host.
pub fn load_local_config(path: impl AsRef<Path>) -> std::io::Result<LocalServiceConfig> {
    let bytes = fs::read(path)?;
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    serde_json::from_slice(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Reads the endpoint publication emitted by the Windows supervisor. The
/// caller may use this to build Redis/Postgres/Neo4j configuration without
/// hard-coding ports or touching the host machine's services.
pub fn load_endpoints(
    path: impl AsRef<Path>,
) -> std::io::Result<BTreeMap<String, ServiceEndpoint>> {
    let bytes = fs::read(path)?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut result = BTreeMap::new();
    let items = match &value {
        serde_json::Value::Array(items) => items.iter().collect::<Vec<_>>(),
        serde_json::Value::Object(_) => vec![&value],
        _ => Vec::new(),
    };
    {
        for item in items {
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(port) = item
                .get("port")
                .and_then(|v| v.as_u64())
                .and_then(|p| u16::try_from(p).ok())
                .filter(|port| *port != 0)
            else {
                continue;
            };
            result.insert(
                name.to_string(),
                ServiceEndpoint {
                    host: item
                        .get("host")
                        .and_then(|v| v.as_str())
                        .unwrap_or("127.0.0.1")
                        .to_string(),
                    port,
                    enabled: item
                        .get("healthy")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                },
            );
        }
    }
    Ok(result)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceState {
    pub instance_id: String,
    pub root: PathBuf,
    pub endpoints: BTreeMap<String, ServiceEndpoint>,
    pub pids: BTreeMap<String, u32>,
}

pub struct LocalServiceSupervisor {
    state: InstanceState,
    children: BTreeMap<LocalService, Child>,
}

impl LocalServiceSupervisor {
    pub fn new(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("data"))?;
        fs::create_dir_all(root.join("logs"))?;
        let instance_id = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        Ok(Self {
            state: InstanceState {
                instance_id,
                root,
                endpoints: BTreeMap::new(),
                pids: BTreeMap::new(),
            },
            children: BTreeMap::new(),
        })
    }
    pub fn state(&self) -> &InstanceState {
        &self.state
    }
    pub fn choose_port(&self, preferred: u16) -> std::io::Result<u16> {
        for p in preferred..preferred.saturating_add(100) {
            if TcpListener::bind(("127.0.0.1", p)).is_ok() {
                return Ok(p);
            }
        }
        TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()
            .map(|a| a.port())
    }
    pub fn endpoint(
        &mut self,
        service: LocalService,
        preferred: u16,
    ) -> std::io::Result<ServiceEndpoint> {
        let key = format!("{service:?}").to_lowercase();
        if let Some(e) = self.state.endpoints.get(&key) {
            return Ok(e.clone());
        }
        let e = ServiceEndpoint {
            host: "127.0.0.1".into(),
            port: self.choose_port(preferred)?,
            enabled: true,
        };
        self.state.endpoints.insert(key, e.clone());
        Ok(e)
    }
    pub fn spawn(
        &mut self,
        service: LocalService,
        executable: &Path,
        args: &[String],
        env: &[(String, String)],
    ) -> std::io::Result<()> {
        if !cfg!(windows) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "local service supervisor is Windows-only",
            ));
        }
        if !executable.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("missing service executable: {}", executable.display()),
            ));
        }
        let log = fs::File::create(
            self.state
                .root
                .join("logs")
                .join(format!("{service:?}.log").to_lowercase()),
        )?;
        let mut command = Command::new(executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command
            .args(args)
            .envs(env.iter().cloned())
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log));
        let child = command.spawn()?;
        self.state
            .pids
            .insert(format!("{service:?}").to_lowercase(), child.id());
        self.children.insert(service, child);
        Ok(())
    }
    pub fn save_state(&self) -> std::io::Result<()> {
        fs::write(
            self.state.root.join("services.json"),
            serde_json::to_vec_pretty(&self.state).unwrap(),
        )
    }
    pub fn stop_all(&mut self) {
        let children = std::mem::take(&mut self.children);
        for (_, mut child) in children {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.state.pids.clear();
        let _ = self.save_state();
    }
}

impl Drop for LocalServiceSupervisor {
    fn drop(&mut self) {
        self.stop_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_loader_accepts_powershell_bom_and_single_service_objects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("endpoints.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(
            br#"{"name":"qdrant","host":"127.0.0.1","port":26333,"healthy":true}"#,
        );
        fs::write(&path, bytes).unwrap();
        assert!(load_endpoints(&path).unwrap()["qdrant"].enabled);
        fs::write(
            &path,
            br#"[{"name":"invalid","port":0},{"name":"overflow","port":65536}]"#,
        )
        .unwrap();
        assert!(load_endpoints(&path).unwrap().is_empty());
    }
    #[test]
    fn live_endpoint_checks_are_local_and_do_not_trust_persisted_health() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(is_live_loopback_endpoint("127.0.0.1", port));
        assert!(!is_live_loopback_endpoint("remote.example", port));
        assert!(!is_live_loopback_endpoint("127.0.0.1", 0));
        drop(listener);
        assert!(!is_live_loopback_endpoint("127.0.0.1", port));
    }
    #[test]
    fn endpoint_loader_rejects_bad_json_and_reads_loopback_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("endpoints.json");
        fs::write(
            &path,
            br#"[{"name":"redis","host":"127.0.0.1","port":26379,"healthy":true}]"#,
        )
        .unwrap();
        let endpoints = load_endpoints(&path).unwrap();
        assert_eq!(endpoints["redis"].port, 26379);
        fs::write(&path, b"broken").unwrap();
        assert!(load_endpoints(&path).is_err());
    }
}
