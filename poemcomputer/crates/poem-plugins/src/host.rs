use base64::Engine as _;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, redirect::Policy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

use crate::PluginError;

pub const HOST_REQUEST_IMPORT: &str = "request";
pub const HOST_REQUIRED_CAPACITY_IMPORT: &str = "required_capacity";
pub const HOST_MODULE: &str = "poem_host";

pub const HOST_ERROR_INVALID_REQUEST: i32 = -1;
pub const HOST_ERROR_PERMISSION_DENIED: i32 = -2;
pub const HOST_ERROR_BUFFER_TOO_SMALL: i32 = -3;
pub const HOST_ERROR_EXECUTION: i32 = -4;

pub trait HostNetworkAuthorizer: Send + Sync {
    fn authorize(&self, url: &Url) -> Result<(), String>;

    fn authorize_socket(&self, host: &str, address: SocketAddr) -> Result<(), String>;

    fn proxy_for(&self, _url: &Url) -> Option<String> {
        None
    }
}

#[derive(Debug)]
pub struct DenyAllNetworkAuthorizer;

impl HostNetworkAuthorizer for DenyAllNetworkAuthorizer {
    fn authorize(&self, _url: &Url) -> Result<(), String> {
        Err("host network policy denies plugin network access".to_string())
    }

    fn authorize_socket(&self, _host: &str, _address: SocketAddr) -> Result<(), String> {
        Err("host network policy denies plugin network access".to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkScheme {
    Http,
    Https,
    Tcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkRule {
    pub scheme: NetworkScheme,
    pub host: String,
    pub port: u16,
    pub allow_private: bool,
    #[serde(default)]
    pub proxy_url: Option<String>,
}

impl NetworkRule {
    pub fn matches_url(&self, url: &Url) -> bool {
        let scheme_matches = matches!(
            (self.scheme, url.scheme()),
            (NetworkScheme::Http, "http") | (NetworkScheme::Https, "https")
        );
        scheme_matches
            && url
                .host_str()
                .is_some_and(|host| host_matches(host, &self.host))
            && url.port_or_known_default() == Some(self.port)
    }
}

#[derive(Clone)]
pub struct HostCapabilityPolicy {
    pub audit_label: String,
    pub network_rules: Vec<NetworkRule>,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub timeout: Duration,
    pub authorizer: Arc<dyn HostNetworkAuthorizer>,
    tcp_connections: Arc<TcpConnectionState>,
}

#[derive(Debug, Default)]
struct TcpConnectionState {
    next_id: AtomicU64,
    connections: Mutex<BTreeMap<u64, AuthorizedTcpConnection>>,
}
#[derive(Debug)]
struct AuthorizedTcpConnection {
    stream: TcpStream,
    host: String,
    address: SocketAddr,
}

impl fmt::Debug for HostCapabilityPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HostCapabilityPolicy")
            .field("audit_label", &self.audit_label)
            .field("network_rules", &self.network_rules)
            .field("max_request_bytes", &self.max_request_bytes)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Default for HostCapabilityPolicy {
    fn default() -> Self {
        Self {
            audit_label: "unidentified-plugin".to_string(),
            network_rules: Vec::new(),
            max_request_bytes: 1024 * 1024,
            max_response_bytes: 2 * 1024 * 1024,
            timeout: Duration::from_secs(15),
            authorizer: Arc::new(DenyAllNetworkAuthorizer),
            tcp_connections: Arc::new(TcpConnectionState::default()),
        }
    }
}

impl HostCapabilityPolicy {
    pub fn has_network_access(&self) -> bool {
        !self.network_rules.is_empty()
    }

    pub(crate) fn snapshot(&self) -> HostCapabilitySnapshot {
        HostCapabilitySnapshot {
            audit_label: self.audit_label.clone(),
            network_rules: self.network_rules.clone(),
            max_request_bytes: self.max_request_bytes,
            max_response_bytes: self.max_response_bytes,
            timeout_ms: self.timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            authorization_broker: None,
        }
    }

    /// Keep the returned lease alive until the worker exits. Serialized static
    /// grants alone cannot authorize network operations in another process.
    pub(crate) fn worker_snapshot(
        &self,
    ) -> Result<(HostCapabilitySnapshot, WorkerAuthorizationLease), String> {
        let (endpoint, lease) = WorkerAuthorizationLease::start(self.authorizer.clone())?;
        let mut snapshot = self.snapshot();
        snapshot.authorization_broker = Some(endpoint);
        Ok((snapshot, lease))
    }

    pub(crate) fn from_snapshot(snapshot: HostCapabilitySnapshot) -> Self {
        let authorizer: Arc<dyn HostNetworkAuthorizer> = match snapshot.authorization_broker {
            Some(endpoint) => Arc::new(RemoteNetworkAuthorizer { endpoint }),
            None => Arc::new(DenyAllNetworkAuthorizer),
        };
        Self {
            audit_label: snapshot.audit_label,
            network_rules: snapshot.network_rules,
            max_request_bytes: snapshot.max_request_bytes,
            max_response_bytes: snapshot.max_response_bytes,
            timeout: Duration::from_millis(snapshot.timeout_ms.max(1)),
            authorizer,
            tcp_connections: Arc::new(TcpConnectionState::default()),
        }
    }

    pub fn authorize_socket(&self, address: SocketAddr) -> bool {
        self.network_rules.iter().any(|rule| {
            rule.scheme == NetworkScheme::Tcp
                && rule.port == address.port()
                && (rule.allow_private || is_public_ip(address.ip()))
                && resolve_rule_addresses(rule)
                    .map(|addresses| addresses.contains(&address))
                    .unwrap_or(false)
                && self
                    .authorizer
                    .authorize_socket(&rule.host, address)
                    .is_ok()
        })
    }

    pub fn execute_request(&self, request_json: &[u8]) -> Result<Vec<u8>, HostRequestFailure> {
        if request_json.len() > self.max_request_bytes {
            return Err(HostRequestFailure::Invalid(format!(
                "host request exceeds {} bytes",
                self.max_request_bytes
            )));
        }
        let request: HostRequest = serde_json::from_slice(request_json)
            .map_err(|error| HostRequestFailure::Invalid(error.to_string()))?;
        match request {
            HostRequest::Http(request) => self.execute_http(request),
            HostRequest::Resolve(request) => self.execute_resolve(request),
            HostRequest::TcpConnect(request) => self.execute_tcp_connect(request),
            HostRequest::TcpWrite(request) => self.execute_tcp_write(request),
            HostRequest::TcpRead(request) => self.execute_tcp_read(request),
            HostRequest::TcpClose(request) => self.execute_tcp_close(request),
        }
    }

    fn execute_tcp_connect(
        &self,
        request: TcpConnectRequest,
    ) -> Result<Vec<u8>, HostRequestFailure> {
        const MAX_CONNECTIONS: usize = 32;
        let rule = self.find_tcp_rule(&request.host, request.port)?;
        let addresses = self.authorized_tcp_addresses(rule)?;
        let mut last_error = None;
        let mut connected = None;
        for address in addresses {
            match TcpStream::connect_timeout(&address, self.timeout) {
                Ok(stream) => {
                    connected = Some((stream, address));
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let (stream, address) = connected.ok_or_else(|| {
            HostRequestFailure::Execution(format!(
                "failed to connect to {}:{}: {}",
                request.host,
                request.port,
                last_error
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| "host resolved to no authorized addresses".to_string())
            ))
        })?;
        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        let mut connections = self.lock_tcp_connections()?;
        if connections.len() >= MAX_CONNECTIONS {
            return Err(HostRequestFailure::Denied(format!(
                "plugin TCP connection limit of {MAX_CONNECTIONS} reached"
            )));
        }
        let connection_id = self
            .tcp_connections
            .next_id
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        connections.insert(
            connection_id,
            AuthorizedTcpConnection {
                stream,
                host: request.host.clone(),
                address,
            },
        );
        tracing::info!(
            target: "poem_plugins::host_audit",
            plugin = %self.audit_label,
            operation = "tcp.connect",
            host = %request.host,
            port = request.port,
            address = %address,
            connection_id,
            outcome = "allowed",
        );
        serialize_host_response(TcpConnectResponse {
            connection_id,
            remote_address: address.to_string(),
        })
    }

    fn execute_tcp_write(&self, request: TcpWriteRequest) -> Result<Vec<u8>, HostRequestFailure> {
        let body = decode_body(Some(request.data), request.encoding.as_deref())?;
        if body.len() > self.max_request_bytes {
            return Err(HostRequestFailure::Invalid(format!(
                "TCP write exceeds {} bytes",
                self.max_request_bytes
            )));
        }
        let mut connections = self.lock_tcp_connections()?;
        let connection = connections.get_mut(&request.connection_id).ok_or_else(|| {
            HostRequestFailure::Invalid(format!(
                "unknown TCP connection: {}",
                request.connection_id
            ))
        })?;
        self.authorizer
            .authorize_socket(&connection.host, connection.address)
            .map_err(HostRequestFailure::Denied)?;
        connection
            .stream
            .write_all(&body)
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        tracing::info!(
            target: "poem_plugins::host_audit",
            plugin = %self.audit_label,
            operation = "tcp.write",
            connection_id = request.connection_id,
            bytes = body.len(),
            outcome = "allowed",
        );
        serialize_host_response(TcpWriteResponse {
            bytes_written: body.len(),
        })
    }

    fn execute_tcp_read(&self, request: TcpReadRequest) -> Result<Vec<u8>, HostRequestFailure> {
        if request.max_bytes == 0 || request.max_bytes > self.max_response_bytes {
            return Err(HostRequestFailure::Invalid(format!(
                "TCP read size must be between 1 and {} bytes",
                self.max_response_bytes
            )));
        }
        let mut buffer = vec![0; request.max_bytes];
        let mut connections = self.lock_tcp_connections()?;
        let connection = connections.get_mut(&request.connection_id).ok_or_else(|| {
            HostRequestFailure::Invalid(format!(
                "unknown TCP connection: {}",
                request.connection_id
            ))
        })?;
        self.authorizer
            .authorize_socket(&connection.host, connection.address)
            .map_err(HostRequestFailure::Denied)?;
        let count = connection
            .stream
            .read(&mut buffer)
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        buffer.truncate(count);
        tracing::info!(
            target: "poem_plugins::host_audit",
            plugin = %self.audit_label,
            operation = "tcp.read",
            connection_id = request.connection_id,
            bytes = count,
            outcome = "allowed",
        );
        serialize_host_response(TcpReadResponse {
            data_base64: base64::engine::general_purpose::STANDARD.encode(&buffer),
            data_text: String::from_utf8(buffer).ok(),
            eof: count == 0,
        })
    }

    fn execute_tcp_close(&self, request: TcpCloseRequest) -> Result<Vec<u8>, HostRequestFailure> {
        let removed = self
            .lock_tcp_connections()?
            .remove(&request.connection_id)
            .is_some();
        if !removed {
            return Err(HostRequestFailure::Invalid(format!(
                "unknown TCP connection: {}",
                request.connection_id
            )));
        }
        tracing::info!(
            target: "poem_plugins::host_audit",
            plugin = %self.audit_label,
            operation = "tcp.close",
            connection_id = request.connection_id,
            outcome = "allowed",
        );
        serialize_host_response(TcpCloseResponse { closed: true })
    }

    fn find_tcp_rule(&self, host: &str, port: u16) -> Result<&NetworkRule, HostRequestFailure> {
        self.network_rules
            .iter()
            .find(|rule| {
                rule.scheme == NetworkScheme::Tcp
                    && rule.host.eq_ignore_ascii_case(host)
                    && rule.port == port
            })
            .ok_or_else(|| {
                HostRequestFailure::Denied(format!("no raw TCP grant matches {host}:{port}"))
            })
    }

    fn authorized_tcp_addresses(
        &self,
        rule: &NetworkRule,
    ) -> Result<Vec<SocketAddr>, HostRequestFailure> {
        let addresses = resolve_host(&rule.host, rule.port)
            .map_err(HostRequestFailure::Execution)?
            .into_iter()
            .filter(|address| rule.allow_private || is_public_ip(address.ip()))
            .filter(|address| {
                self.authorizer
                    .authorize_socket(&rule.host, *address)
                    .is_ok()
            })
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err(HostRequestFailure::Denied(format!(
                "host policy denied all addresses for {}:{}",
                rule.host, rule.port
            )));
        }
        Ok(addresses)
    }

    fn lock_tcp_connections(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, BTreeMap<u64, AuthorizedTcpConnection>>, HostRequestFailure>
    {
        self.tcp_connections
            .connections
            .lock()
            .map_err(|_| HostRequestFailure::Execution("TCP connection state is poisoned".into()))
    }

    fn execute_resolve(&self, request: ResolveRequest) -> Result<Vec<u8>, HostRequestFailure> {
        let rule = self
            .network_rules
            .iter()
            .find(|rule| {
                rule.scheme == NetworkScheme::Tcp
                    && rule.host.eq_ignore_ascii_case(&request.host)
                    && rule.port == request.port
            })
            .ok_or_else(|| {
                HostRequestFailure::Denied(format!(
                    "no raw TCP grant matches {}:{}",
                    request.host, request.port
                ))
            })?;
        let addresses =
            resolve_host(&rule.host, rule.port).map_err(HostRequestFailure::Execution)?;
        let addresses = addresses
            .into_iter()
            .filter(|address| rule.allow_private || is_public_ip(address.ip()))
            .filter(|address| {
                self.authorizer
                    .authorize_socket(&rule.host, *address)
                    .is_ok()
            })
            .map(|address| address.to_string())
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err(HostRequestFailure::Denied(format!(
                "host policy denied all addresses for {}:{}",
                request.host, request.port
            )));
        }
        tracing::info!(
            target: "poem_plugins::host_audit",
            plugin = %self.audit_label,
            operation = "network.resolve",
            host = %request.host,
            port = request.port,
            address_count = addresses.len(),
            outcome = "allowed",
        );
        serde_json::to_vec(&HostResponse::ok(ResolveResponse { addresses }))
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))
    }

    fn execute_http(&self, request: HttpRequest) -> Result<Vec<u8>, HostRequestFailure> {
        let url = Url::parse(&request.url)
            .map_err(|error| HostRequestFailure::Invalid(format!("invalid URL: {error}")))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(HostRequestFailure::Invalid(
                "URL user information is forbidden".to_string(),
            ));
        }
        let rule = self
            .network_rules
            .iter()
            .find(|rule| rule.matches_url(&url))
            .ok_or_else(|| {
                HostRequestFailure::Denied(format!(
                    "no plugin network grant matches {}",
                    request.url
                ))
            })?;
        if let Err(error) = self.authorizer.authorize(&url) {
            tracing::warn!(
                target: "poem_plugins::host_audit",
                plugin = %self.audit_label,
                operation = "http.request",
                url = %url,
                outcome = "denied",
                reason = %error,
            );
            return Err(HostRequestFailure::Denied(error));
        }

        let host = url
            .host_str()
            .ok_or_else(|| HostRequestFailure::Invalid("URL has no host".to_string()))?;
        let addresses = resolve_host(host, rule.port).map_err(HostRequestFailure::Execution)?;
        if addresses.is_empty() {
            return Err(HostRequestFailure::Execution(
                "host resolved to no addresses".to_string(),
            ));
        }
        if !rule.allow_private && addresses.iter().any(|address| !is_public_ip(address.ip())) {
            return Err(HostRequestFailure::Denied(format!(
                "private, loopback, link-local, or multicast destination is not allowed: {host}"
            )));
        }

        let method = Method::from_bytes(request.method.as_bytes())
            .map_err(|error| HostRequestFailure::Invalid(format!("invalid method: {error}")))?;
        if !matches!(
            method,
            Method::GET
                | Method::HEAD
                | Method::POST
                | Method::PUT
                | Method::PATCH
                | Method::DELETE
        ) {
            return Err(HostRequestFailure::Denied(format!(
                "HTTP method is not allowed: {method}"
            )));
        }
        let headers = parse_headers(request.headers)?;
        let body = decode_body(request.body, request.body_encoding.as_deref())?;
        if body.len() > self.max_request_bytes {
            return Err(HostRequestFailure::Invalid(format!(
                "HTTP request body exceeds {} bytes",
                self.max_request_bytes
            )));
        }

        let mut client_builder = Client::builder()
            .timeout(self.timeout)
            .redirect(Policy::none())
            .no_proxy()
            .resolve_to_addrs(host, &addresses);
        if let Some(proxy) = rule
            .proxy_url
            .clone()
            .or_else(|| self.authorizer.proxy_for(&url))
        {
            client_builder = client_builder.proxy(
                reqwest::Proxy::all(&proxy)
                    .map_err(|error| HostRequestFailure::Execution(error.to_string()))?,
            );
        }
        let client = client_builder
            .build()
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        self.authorizer
            .authorize(&url)
            .map_err(HostRequestFailure::Denied)?;
        let mut builder = client.request(method, url).headers(headers);
        if !body.is_empty() {
            builder = builder.body(body);
        }
        let mut response = builder
            .send()
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        let status = response.status().as_u16();
        let headers = response_headers(response.headers());
        let mut body = Vec::new();
        response
            .by_ref()
            .take(self.max_response_bytes.saturating_add(1) as u64)
            .read_to_end(&mut body)
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))?;
        if body.len() > self.max_response_bytes {
            return Err(HostRequestFailure::Execution(format!(
                "HTTP response exceeds {} bytes",
                self.max_response_bytes
            )));
        }
        tracing::info!(
            target: "poem_plugins::host_audit",
            plugin = %self.audit_label,
            operation = "http.request",
            method = %request.method,
            url = %request.url,
            status,
            response_bytes = body.len(),
            outcome = "allowed",
        );
        let response = HttpResponse {
            status,
            headers,
            body_base64: base64::engine::general_purpose::STANDARD.encode(&body),
            body_text: String::from_utf8(body).ok(),
        };
        serde_json::to_vec(&HostResponse::ok(response))
            .map_err(|error| HostRequestFailure::Execution(error.to_string()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HostCapabilitySnapshot {
    audit_label: String,
    network_rules: Vec<NetworkRule>,
    max_request_bytes: usize,
    max_response_bytes: usize,
    timeout_ms: u64,
    #[serde(default)]
    authorization_broker: Option<WorkerAuthorizationEndpoint>,
}

const AUTHORIZATION_MAX_BYTES: usize = 16 * 1024;
const AUTHORIZATION_IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Serialize, Deserialize)]
struct WorkerAuthorizationEndpoint {
    address: SocketAddr,
    token: String,
}
impl fmt::Debug for WorkerAuthorizationEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkerAuthorizationEndpoint")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum WorkerAuthorizationAction {
    Url { url: String },
    Socket { host: String, address: SocketAddr },
    Proxy { url: String },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerAuthorizationRequest {
    token: String,
    action: WorkerAuthorizationAction,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerAuthorizationResponse {
    allowed: bool,
    proxy: Option<String>,
}

/// The listener is reachable only while one invocation is active. The token is
/// a worker protocol capability, never exposed to WASM guest memory or logs.
pub(crate) struct WorkerAuthorizationLease {
    stopped: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for WorkerAuthorizationLease {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // A host-supplied authorizer may itself block. Never hold worker teardown
        // hostage to it; socket requests expire and the listener stops on return.
        if let Some(thread) = self.thread.take() {
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}
impl WorkerAuthorizationLease {
    fn start(
        authorizer: Arc<dyn HostNetworkAuthorizer>,
    ) -> Result<(WorkerAuthorizationEndpoint, Self), String> {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let endpoint = WorkerAuthorizationEndpoint {
            address: listener.local_addr().map_err(|e| e.to_string())?,
            token: format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
        };
        let token = endpoint.token.clone();
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = stopped.clone();
        let thread = std::thread::Builder::new()
            .name("plugin-worker-authority".into())
            .spawn(move || {
                let mut requests = 0usize;
                while !stop.load(Ordering::Acquire) && requests < 4096 {
                    let (mut stream, _) = match listener.accept() {
                        Ok(value) => value,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(_) => break,
                    };
                    requests += 1;
                    // Winsock can inherit the listener's nonblocking mode.
                    // Frame reads use deadlines on blocking I/O; otherwise an
                    // accepted connection can fail before its first bytes arrive.
                    if stream.set_nonblocking(false).is_err()
                        || stream
                            .set_read_timeout(Some(AUTHORIZATION_IO_TIMEOUT))
                            .is_err()
                        || stream
                            .set_write_timeout(Some(AUTHORIZATION_IO_TIMEOUT))
                            .is_err()
                    {
                        continue;
                    }
                    let mut response = (|| -> Result<WorkerAuthorizationResponse, String> {
                        let request: WorkerAuthorizationRequest =
                            read_authorization_frame(&mut stream)?;
                        if request.token != token || stop.load(Ordering::Acquire) {
                            return Err("Worker authorization capability is invalid".into());
                        }
                        let proxy = match request.action {
                            WorkerAuthorizationAction::Url { url } => {
                                authorizer
                                    .authorize(&Url::parse(&url).map_err(|e| e.to_string())?)?;
                                None
                            }
                            WorkerAuthorizationAction::Socket { host, address } => {
                                authorizer.authorize_socket(&host, address)?;
                                None
                            }
                            WorkerAuthorizationAction::Proxy { url } => {
                                let url = Url::parse(&url).map_err(|e| e.to_string())?;
                                authorizer.authorize(&url)?;
                                authorizer.proxy_for(&url)
                            }
                        };
                        if stop.load(Ordering::Acquire) {
                            return Err("Worker authorization lease ended".into());
                        }
                        Ok(WorkerAuthorizationResponse {
                            allowed: true,
                            proxy,
                        })
                    })()
                    .unwrap_or(WorkerAuthorizationResponse {
                        allowed: false,
                        proxy: None,
                    });
                    if stop.load(Ordering::Acquire) {
                        response = WorkerAuthorizationResponse {
                            allowed: false,
                            proxy: None,
                        };
                    }
                    let _ = write_authorization_frame(&mut stream, &response);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok((
            endpoint,
            Self {
                stopped,
                thread: Some(thread),
            },
        ))
    }
}

fn read_authorization_frame<T: serde::de::DeserializeOwned>(
    stream: &mut TcpStream,
) -> Result<T, String> {
    let deadline = std::time::Instant::now() + AUTHORIZATION_IO_TIMEOUT;
    let mut length = [0u8; 4];
    read_authorization_bytes(stream, &mut length, deadline)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > AUTHORIZATION_MAX_BYTES {
        return Err("Worker authorization frame exceeds budget".into());
    }
    let mut bytes = vec![0; length];
    read_authorization_bytes(stream, &mut bytes, deadline)?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
fn read_authorization_bytes(
    stream: &mut TcpStream,
    mut bytes: &mut [u8],
    deadline: std::time::Instant,
) -> Result<(), String> {
    while !bytes.is_empty() {
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .ok_or("Worker authorization timed out")?;
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|e| e.to_string())?;
        let count = stream.read(bytes).map_err(|e| e.to_string())?;
        if count == 0 {
            return Err("Worker authorization channel closed".into());
        }
        bytes = &mut bytes[count..];
    }
    Ok(())
}
fn write_authorization_frame<T: Serialize>(
    stream: &mut TcpStream,
    value: &T,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() > AUTHORIZATION_MAX_BYTES {
        return Err("Worker authorization frame exceeds budget".into());
    }
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|_| stream.write_all(&bytes))
        .map_err(|e| e.to_string())
}

struct RemoteNetworkAuthorizer {
    endpoint: WorkerAuthorizationEndpoint,
}
impl RemoteNetworkAuthorizer {
    fn request(
        &self,
        action: WorkerAuthorizationAction,
    ) -> Result<WorkerAuthorizationResponse, String> {
        if !self.endpoint.address.ip().is_loopback() || self.endpoint.token.len() != 64 {
            return Err("Invalid worker authorization endpoint".into());
        }
        let mut stream =
            TcpStream::connect_timeout(&self.endpoint.address, AUTHORIZATION_IO_TIMEOUT)
                .map_err(|_| "Worker authorization broker is unavailable")?;
        stream
            .set_read_timeout(Some(AUTHORIZATION_IO_TIMEOUT))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(AUTHORIZATION_IO_TIMEOUT))
            .map_err(|e| e.to_string())?;
        write_authorization_frame(
            &mut stream,
            &WorkerAuthorizationRequest {
                token: self.endpoint.token.clone(),
                action,
            },
        )?;
        let response: WorkerAuthorizationResponse = read_authorization_frame(&mut stream)?;
        if !response.allowed {
            return Err("Host denied current worker network authority".into());
        }
        Ok(response)
    }
}
impl HostNetworkAuthorizer for RemoteNetworkAuthorizer {
    fn authorize(&self, url: &Url) -> Result<(), String> {
        self.request(WorkerAuthorizationAction::Url {
            url: url.as_str().into(),
        })
        .map(|_| ())
    }

    fn authorize_socket(&self, host: &str, address: SocketAddr) -> Result<(), String> {
        self.request(WorkerAuthorizationAction::Socket {
            host: host.into(),
            address,
        })
        .map(|_| ())
    }
    fn proxy_for(&self, url: &Url) -> Option<String> {
        self.request(WorkerAuthorizationAction::Proxy {
            url: url.as_str().into(),
        })
        .ok()
        .and_then(|response| response.proxy)
    }
}

#[derive(Debug)]
pub enum HostRequestFailure {
    Invalid(String),
    Denied(String),
    Execution(String),
}

impl HostRequestFailure {
    pub fn return_code(&self) -> i32 {
        match self {
            Self::Invalid(_) => HOST_ERROR_INVALID_REQUEST,
            Self::Denied(_) => HOST_ERROR_PERMISSION_DENIED,
            Self::Execution(_) => HOST_ERROR_EXECUTION,
        }
    }

    pub fn response_bytes(&self) -> Vec<u8> {
        let (code, message) = match self {
            Self::Invalid(message) => ("invalid_request", message),
            Self::Denied(message) => ("permission_denied", message),
            Self::Execution(message) => ("execution_failed", message),
        };
        serde_json::to_vec(&HostResponse::<serde_json::Value>::error(code, message))
            .unwrap_or_else(|_| b"{\"ok\":false,\"code\":\"serialization_failed\"}".to_vec())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum HostRequest {
    Http(HttpRequest),
    Resolve(ResolveRequest),
    TcpConnect(TcpConnectRequest),
    TcpWrite(TcpWriteRequest),
    TcpRead(TcpReadRequest),
    TcpClose(TcpCloseRequest),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpRequest {
    method: String,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    body: Option<String>,
    body_encoding: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveRequest {
    host: String,
    port: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TcpConnectRequest {
    host: String,
    port: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TcpWriteRequest {
    connection_id: u64,
    data: String,
    encoding: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TcpReadRequest {
    connection_id: u64,
    max_bytes: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TcpCloseRequest {
    connection_id: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HttpResponse {
    status: u16,
    headers: BTreeMap<String, String>,
    body_base64: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_text: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ResolveResponse {
    addresses: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TcpConnectResponse {
    connection_id: u64,
    remote_address: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TcpWriteResponse {
    bytes_written: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TcpReadResponse {
    data_base64: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_text: Option<String>,
    eof: bool,
}

#[derive(Debug, Serialize)]
struct TcpCloseResponse {
    closed: bool,
}

#[derive(Debug, Serialize)]
struct HostResponse<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl<T: Serialize> HostResponse<T> {
    fn ok(value: T) -> Self {
        Self {
            ok: true,
            value: Some(value),
            code: None,
            error: None,
        }
    }

    fn error(code: &str, error: &str) -> Self {
        Self {
            ok: false,
            value: None,
            code: Some(code.to_string()),
            error: Some(error.to_string()),
        }
    }
}

fn serialize_host_response<T: Serialize>(value: T) -> Result<Vec<u8>, HostRequestFailure> {
    serde_json::to_vec(&HostResponse::ok(value))
        .map_err(|error| HostRequestFailure::Execution(error.to_string()))
}

fn parse_headers(headers: BTreeMap<String, String>) -> Result<HeaderMap, HostRequestFailure> {
    if headers.len() > 64 {
        return Err(HostRequestFailure::Invalid(
            "too many HTTP headers".to_string(),
        ));
    }
    let mut result = HeaderMap::new();
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "content-length"
                | "connection"
                | "transfer-encoding"
                | "upgrade"
                | "proxy-authorization"
                | "proxy-connection"
        ) {
            return Err(HostRequestFailure::Denied(format!(
                "HTTP header is controlled by the host: {name}"
            )));
        }
        if name.len() + value.len() > 16 * 1024 {
            return Err(HostRequestFailure::Invalid(format!(
                "HTTP header is too large: {name}"
            )));
        }
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| HostRequestFailure::Invalid(error.to_string()))?;
        let value = HeaderValue::from_str(&value)
            .map_err(|error| HostRequestFailure::Invalid(error.to_string()))?;
        result.append(name, value);
    }
    Ok(result)
}

fn decode_body(
    body: Option<String>,
    encoding: Option<&str>,
) -> Result<Vec<u8>, HostRequestFailure> {
    let Some(body) = body else {
        return Ok(Vec::new());
    };
    match encoding.unwrap_or("utf8") {
        "utf8" => Ok(body.into_bytes()),
        "base64" => base64::engine::general_purpose::STANDARD
            .decode(body)
            .map_err(|error| HostRequestFailure::Invalid(error.to_string())),
        other => Err(HostRequestFailure::Invalid(format!(
            "unsupported body encoding: {other}"
        ))),
    }
}

fn response_headers(headers: &HeaderMap) -> BTreeMap<String, String> {
    const EXPOSED: &[&str] = &[
        "content-type",
        "content-length",
        "location",
        "etag",
        "last-modified",
        "retry-after",
        "cache-control",
    ];
    EXPOSED
        .iter()
        .filter_map(|name| {
            headers
                .get(*name)
                .and_then(|value| value.to_str().ok())
                .map(|value| ((*name).to_string(), value.to_string()))
        })
        .collect()
}

fn host_matches(host: &str, pattern: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let pattern = pattern.to_ascii_lowercase();
    if let Some(suffix) = pattern.strip_prefix("*.") {
        host != suffix && host.ends_with(&format!(".{suffix}"))
    } else {
        host == pattern
    }
}

fn resolve_rule_addresses(rule: &NetworkRule) -> Result<Vec<SocketAddr>, String> {
    resolve_host(&rule.host, rule.port)
}

fn resolve_host(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    (host, port)
        .to_socket_addrs()
        .map(|addresses| {
            let mut addresses = addresses.collect::<Vec<_>>();
            addresses.sort();
            addresses.dedup();
            addresses
        })
        .map_err(|error| format!("failed to resolve {host}:{port}: {error}"))
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && !ip.is_unspecified()
                && !ip.is_multicast()
        }
        IpAddr::V6(ip) => {
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && (ip.segments()[0] & 0xfe00) != 0xfc00
                && (ip.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

pub fn validate_network_rule(rule: &NetworkRule) -> Result<(), PluginError> {
    if rule.host.trim().is_empty() || rule.host.contains('/') || rule.host.contains('@') {
        return Err(PluginError::InvalidInput {
            reason: format!("invalid network host: {}", rule.host),
        });
    }
    if rule.host == "*" || rule.host.starts_with("*.") {
        return Err(PluginError::InvalidInput {
            reason: "plugin network wildcards are forbidden; declare exact hosts".to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn worker_snapshot_requires_live_broker_and_preserves_current_source_checks() {
        struct PolicyAuthorizer {
            path: std::path::PathBuf,
        }
        impl HostNetworkAuthorizer for PolicyAuthorizer {
            fn authorize(&self, _: &Url) -> Result<(), String> {
                crate::source_policy::snapshot(&self.path)?
                    .policy
                    .check_package(&"a".repeat(64))
            }
            fn authorize_socket(&self, _: &str, _: SocketAddr) -> Result<(), String> {
                self.authorize(&Url::parse("https://example.org").unwrap())
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("policy.json");
        let mut policy = HostCapabilityPolicy::default();
        policy.authorizer = Arc::new(PolicyAuthorizer { path: path.clone() });
        let url = Url::parse("https://example.org").unwrap();
        let address = "127.0.0.1:443".parse().unwrap();
        let static_worker = HostCapabilityPolicy::from_snapshot(policy.snapshot());
        assert!(static_worker.authorizer.authorize(&url).is_err());
        let (snapshot, lease) = policy.worker_snapshot().unwrap();
        let snapshot = serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        let worker = HostCapabilityPolicy::from_snapshot(snapshot);
        worker.authorizer.authorize(&url).unwrap();
        worker
            .authorizer
            .authorize_socket("example.org", address)
            .unwrap();
        let mut source = crate::source_policy::Policy::default();
        source.revoked_packages.insert("a".repeat(64));
        std::fs::write(&path, serde_json::to_vec(&source).unwrap()).unwrap();
        assert!(worker.authorizer.authorize(&url).is_err());
        assert!(
            worker
                .authorizer
                .authorize_socket("example.org", address)
                .is_err()
        );
        drop(lease);
        assert!(worker.authorizer.authorize(&url).is_err());
    }

    #[test]
    fn worker_broker_accepts_delayed_and_fragmented_authorization_frames() {
        let mut policy = HostCapabilityPolicy::default();
        policy.authorizer = Arc::new(AllowAllNetworkAuthorizer);
        let (snapshot, _lease) = policy.worker_snapshot().unwrap();
        let endpoint = snapshot.authorization_broker.unwrap();
        let mut stream = TcpStream::connect(endpoint.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let request = WorkerAuthorizationRequest {
            token: endpoint.token.clone(),
            action: WorkerAuthorizationAction::Url {
                url: "https://example.org".into(),
            },
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        let length = (bytes.len() as u32).to_be_bytes();
        // Let accept finish before sending, then split both the length and
        // body across reads. No thread-global environment or port is changed.
        std::thread::sleep(Duration::from_millis(100));
        for part in [&length[..2], &length[2..], &bytes[..7], &bytes[7..]] {
            stream.write_all(part).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        let response: WorkerAuthorizationResponse = read_authorization_frame(&mut stream).unwrap();
        assert!(response.allowed);
        drop(stream);

        // A peer that sends no frame still expires, and must not prevent the
        // broker from accepting later legitimate authorization requests.
        let mut idle = TcpStream::connect(endpoint.address).unwrap();
        idle.set_read_timeout(Some(AUTHORIZATION_IO_TIMEOUT + Duration::from_secs(2)))
            .unwrap();
        let mut length = [0u8; 4];
        idle.read_exact(&mut length).unwrap();
        let length = u32::from_be_bytes(length) as usize;
        assert!(length <= AUTHORIZATION_MAX_BYTES);
        let mut bytes = vec![0u8; length];
        idle.read_exact(&mut bytes).unwrap();
        let response: WorkerAuthorizationResponse = serde_json::from_slice(&bytes).unwrap();
        assert!(!response.allowed);
        RemoteNetworkAuthorizer { endpoint }
            .authorize(&Url::parse("https://example.org").unwrap())
            .unwrap();
    }

    #[test]
    fn worker_broker_rejects_forged_token_and_oversized_frame() {
        let mut policy = HostCapabilityPolicy::default();
        policy.authorizer = Arc::new(AllowAllNetworkAuthorizer);
        let (snapshot, _lease) = policy.worker_snapshot().unwrap();
        let mut endpoint = snapshot.authorization_broker.unwrap();
        let mut stream = TcpStream::connect(endpoint.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(&((AUTHORIZATION_MAX_BYTES + 1) as u32).to_be_bytes())
            .unwrap();
        let response: WorkerAuthorizationResponse = read_authorization_frame(&mut stream).unwrap();
        assert!(!response.allowed);
        endpoint.token = "0".repeat(64);
        assert!(
            RemoteNetworkAuthorizer { endpoint }
                .authorize(&Url::parse("https://example.org").unwrap())
                .is_err()
        );
    }

    #[derive(Debug)]
    struct AllowAllNetworkAuthorizer;

    impl HostNetworkAuthorizer for AllowAllNetworkAuthorizer {
        fn authorize(&self, _url: &Url) -> Result<(), String> {
            Ok(())
        }

        fn authorize_socket(&self, _host: &str, _address: SocketAddr) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn host_patterns_do_not_match_the_wildcard_apex() {
        assert!(host_matches("api.example.com", "*.example.com"));
        assert!(!host_matches("example.com", "*.example.com"));
        assert!(!host_matches("evil-example.com", "*.example.com"));
    }

    #[test]
    fn private_addresses_are_not_public() {
        assert!(!is_public_ip("127.0.0.1".parse().unwrap()));
        assert!(!is_public_ip("10.0.0.1".parse().unwrap()));
        assert!(!is_public_ip("::1".parse().unwrap()));
        assert!(is_public_ip("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn unrestricted_and_raw_tcp_wildcard_rules_are_rejected() {
        assert!(
            validate_network_rule(&NetworkRule {
                scheme: NetworkScheme::Https,
                host: "*".to_string(),
                port: 443,
                allow_private: false,
                proxy_url: None,
            })
            .is_err()
        );
        assert!(
            validate_network_rule(&NetworkRule {
                scheme: NetworkScheme::Tcp,
                host: "*.example.com".to_string(),
                port: 443,
                allow_private: false,
                proxy_url: None,
            })
            .is_err()
        );
    }

    #[test]
    fn http_proxy_enforces_private_grant_and_returns_bounded_structured_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let count = stream.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /data HTTP/1.1"));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nSet-Cookie: secret=yes\r\nConnection: close\r\n\r\nhello",
                )
                .unwrap();
        });
        let policy = HostCapabilityPolicy {
            network_rules: vec![NetworkRule {
                scheme: NetworkScheme::Http,
                host: "127.0.0.1".to_string(),
                port: address.port(),
                allow_private: true,
                proxy_url: None,
            }],
            authorizer: Arc::new(AllowAllNetworkAuthorizer),
            ..HostCapabilityPolicy::default()
        };
        let response = policy
            .execute_request(
                serde_json::json!({
                    "operation": "http",
                    "method": "GET",
                    "url": format!("http://127.0.0.1:{}/data", address.port()),
                    "headers": {}
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        server.join().unwrap();
        let response: serde_json::Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["value"]["status"], 200);
        assert_eq!(response["value"]["bodyText"], "hello");
        assert_eq!(response["value"]["headers"]["content-type"], "text/plain");
        assert!(response["value"]["headers"].get("set-cookie").is_none());
    }

    #[test]
    fn http_proxy_intersects_plugin_grants_with_host_policy() {
        let policy = HostCapabilityPolicy {
            network_rules: vec![NetworkRule {
                scheme: NetworkScheme::Https,
                host: "example.com".to_string(),
                port: 443,
                allow_private: false,
                proxy_url: None,
            }],
            ..HostCapabilityPolicy::default()
        };
        let error = policy
            .execute_request(
                br#"{"operation":"http","method":"GET","url":"https://example.com/","headers":{}}"#,
            )
            .unwrap_err();
        assert!(matches!(error, HostRequestFailure::Denied(_)));
    }

    #[test]
    fn raw_tcp_resolution_only_returns_explicitly_granted_addresses() {
        let policy = HostCapabilityPolicy {
            network_rules: vec![NetworkRule {
                scheme: NetworkScheme::Tcp,
                host: "127.0.0.1".to_string(),
                port: 4242,
                allow_private: true,
                proxy_url: None,
            }],
            authorizer: Arc::new(AllowAllNetworkAuthorizer),
            ..HostCapabilityPolicy::default()
        };
        let response = policy
            .execute_request(br#"{"operation":"resolve","host":"127.0.0.1","port":4242}"#)
            .unwrap();
        let response: serde_json::Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["value"]["addresses"][0], "127.0.0.1:4242");
        assert!(
            policy
                .execute_request(br#"{"operation":"resolve","host":"127.0.0.1","port":4243}"#,)
                .is_err()
        );
    }

    #[test]
    fn raw_tcp_proxy_manages_a_bounded_connection_lifecycle() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4];
            stream.read_exact(&mut request).unwrap();
            assert_eq!(&request, b"ping");
            stream.write_all(b"pong").unwrap();
        });
        let policy = HostCapabilityPolicy {
            network_rules: vec![NetworkRule {
                scheme: NetworkScheme::Tcp,
                host: "127.0.0.1".to_string(),
                port: address.port(),
                allow_private: true,
                proxy_url: None,
            }],
            authorizer: Arc::new(AllowAllNetworkAuthorizer),
            ..HostCapabilityPolicy::default()
        };
        let connect = policy
            .execute_request(
                serde_json::json!({
                    "operation": "tcp_connect",
                    "host": "127.0.0.1",
                    "port": address.port()
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        let connect: serde_json::Value = serde_json::from_slice(&connect).unwrap();
        let connection_id = connect["value"]["connectionId"].as_u64().unwrap();
        let write = policy
            .execute_request(
                serde_json::json!({
                    "operation": "tcp_write",
                    "connection_id": connection_id,
                    "data": "ping",
                    "encoding": "utf8"
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        let write: serde_json::Value = serde_json::from_slice(&write).unwrap();
        assert_eq!(write["value"]["bytesWritten"], 4);
        let read = policy
            .execute_request(
                serde_json::json!({
                    "operation": "tcp_read",
                    "connection_id": connection_id,
                    "max_bytes": 4
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        let read: serde_json::Value = serde_json::from_slice(&read).unwrap();
        assert_eq!(read["value"]["dataText"], "pong");
        let close = policy
            .execute_request(
                serde_json::json!({
                    "operation": "tcp_close",
                    "connection_id": connection_id
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        let close: serde_json::Value = serde_json::from_slice(&close).unwrap();
        assert_eq!(close["value"]["closed"], true);
        assert!(
            policy
                .execute_request(
                    serde_json::json!({
                        "operation": "tcp_read",
                        "connection_id": connection_id,
                        "max_bytes": 1
                    })
                    .to_string()
                    .as_bytes(),
                )
                .is_err()
        );
        server.join().unwrap();
    }
}
