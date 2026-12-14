use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    Codex,
    Dsh,
    Openclaw,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeConfig {
    pub engine: EngineKind,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: PathBuf,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub token_env: Option<String>,
    /// Base64url Ed25519 32-byte seed supplied by the developer's secret manager.
    #[serde(default)]
    pub device_key_env: Option<String>,
    #[serde(default = "protocol")]
    pub gateway_protocol: u32,
    #[serde(default = "scopes")]
    pub gateway_scopes: Vec<String>,
    #[serde(default = "timeout")]
    pub request_timeout_ms: u64,
    #[serde(default = "run_timeout")]
    pub run_timeout_ms: u64,
}
fn protocol() -> u32 {
    4
}
fn timeout() -> u64 {
    30_000
}
fn run_timeout() -> u64 {
    300_000
}
fn scopes() -> Vec<String> {
    vec![
        "operator.read".into(),
        "operator.write".into(),
        "operator.approvals".into(),
    ]
}
impl BridgeConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.cwd.is_absolute() || !self.cwd.is_dir() {
            return Err(Error::Config(
                "cwd must name an existing absolute directory".into(),
            ));
        }
        if !(100..=300_000).contains(&self.request_timeout_ms)
            || !(100..=86_400_000).contains(&self.run_timeout_ms)
        {
            return Err(Error::Config(
                "request timeout must be 100..300000 ms; run timeout 100..86400000 ms".into(),
            ));
        }
        if self.args.len() > 128 || self.args.iter().any(|a| a.contains('\0')) {
            return Err(Error::Config("invalid process arguments".into()));
        }
        for name in [&self.token_env, &self.device_key_env]
            .into_iter()
            .flatten()
        {
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(Error::Config(
                    "invalid secret environment variable name".into(),
                ));
            }
        }
        match self.engine {
            EngineKind::Openclaw => {
                let url = url::Url::parse(
                    self.endpoint
                        .as_deref()
                        .ok_or_else(|| Error::Config("OpenClaw requires endpoint".into()))?,
                )
                .map_err(|e| Error::Config(e.to_string()))?;
                let local = match url.host() {
                    Some(url::Host::Domain(h)) => h == "localhost",
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    _ => false,
                };
                if !(url.scheme() == "wss" || url.scheme() == "ws" && local)
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.fragment().is_some()
                    || url.query().is_some()
                {
                    return Err(Error::Config("Gateway requires WSS (WS only loopback), without URL credentials, query or fragment".into()));
                }
                if self.device_key_env.is_none() {
                    return Err(Error::Config(
                        "OpenClaw requires deviceKeyEnv; device identity/pairing is never bypassed"
                            .into(),
                    ));
                }
                if self.gateway_protocol == 0
                    || self.gateway_scopes.iter().any(|s| {
                        !["operator.read", "operator.write", "operator.approvals"]
                            .contains(&s.as_str())
                    })
                {
                    return Err(Error::Config("invalid Gateway protocol/scopes".into()));
                }
            }
            EngineKind::Codex | EngineKind::Dsh => {
                if self.endpoint.is_some() {
                    return Err(Error::Config(
                        "stdio engines cannot declare a Gateway endpoint".into(),
                    ));
                }
                if let Some(command) = &self.command
                    && (command.trim().is_empty()
                        || command.contains('\0')
                        || command.to_ascii_lowercase().ends_with(".cmd")
                        || command.to_ascii_lowercase().ends_with(".bat"))
                {
                    return Err(Error::Config(
                        "use an executable (or node + CLI entry), not a batch/shell command".into(),
                    ));
                }
                if self.engine == EngineKind::Dsh
                    && (self.provider.as_deref().is_none_or(str::is_empty)
                        || self.model.as_deref().is_none_or(str::is_empty))
                {
                    return Err(Error::Config(
                        "DSH requires explicit provider and model for initialize".into(),
                    ));
                }
            }
        }
        Err(Error::Config(
            "Agent bridge is temporarily disabled until controlled network and filesystem isolation is available".into(),
        ))
    }
    pub fn executable(&self) -> String {
        self.command.clone().unwrap_or_else(|| {
            match self.engine {
                EngineKind::Codex => "codex",
                EngineKind::Dsh => "dsh",
                EngineKind::Openclaw => "",
            }
            .into()
        })
    }
    pub fn arguments(&self) -> Vec<String> {
        if !self.args.is_empty() {
            return self.args.clone();
        }
        match self.engine {
            EngineKind::Codex => vec!["app-server".into()],
            EngineKind::Dsh => vec!["--profile".into(), "sdk".into()],
            EngineKind::Openclaw => vec![],
        }
    }
}
