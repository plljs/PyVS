//! Redis byte-stream transports. All hops share a single deadline and guarded addresses.
use poem_sandbox::NetworkGuard;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub(crate) trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}
pub(crate) type Stream = Box<dyn Io>;
pub(super) fn remaining(deadline: Instant) -> std::io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "Redis deadline exceeded"))
}
struct DeadlineStream {
    socket: TcpStream,
    deadline: Arc<Mutex<Instant>>,
}
impl DeadlineStream {
    fn deadline(&self) -> Instant {
        *self.deadline.lock().unwrap_or_else(|p| p.into_inner())
    }
}
impl Read for DeadlineStream {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        loop {
            self.socket
                .set_read_timeout(Some(remaining(self.deadline())?))?;
            match self.socket.read(b) {
                // Windows socket timeout precision can expire before our monotonic
                // deadline. Do not turn that rounding into an early fail-open.
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) && Instant::now() < self.deadline() =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
}
impl Write for DeadlineStream {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        loop {
            self.socket
                .set_write_timeout(Some(remaining(self.deadline())?))?;
            match self.socket.write(b) {
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) && Instant::now() < self.deadline() =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.socket
            .set_write_timeout(Some(remaining(self.deadline())?))?;
        self.socket.flush()
    }
}
pub(super) fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}
pub(super) fn guarded_url(host: &str, port: u16, tls: bool) -> String {
    format!(
        "{}://{}",
        if tls { "https" } else { "http" },
        authority(host, port)
    )
}
pub(crate) fn tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    config_with_roots(roots)
}
#[cfg(test)]
pub(super) fn test_tls_config(
    certs: Vec<rustls::pki_types::CertificateDer<'static>>,
) -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in certs {
        roots.add(cert).unwrap();
    }
    config_with_roots(roots).unwrap()
}
fn config_with_roots(roots: rustls::RootCertStore) -> Result<Arc<rustls::ClientConfig>, String> {
    // Explicit provider avoids process-global provider ambiguity with reqwest's feature union.
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| "Redis TLS configuration failed")?
        .with_root_certificates(roots)
        .with_no_client_auth(),
    ))
}
fn tls(
    mut stream: Stream,
    host: &str,
    config: Arc<rustls::ClientConfig>,
    deadline: Instant,
) -> Result<Stream, String> {
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| "Redis TLS server name invalid")?;
    let mut connection = rustls::ClientConnection::new(config, name)
        .map_err(|_| "Redis TLS initialization failed")?;
    while connection.is_handshaking() {
        remaining(deadline).map_err(|_| "Redis TLS deadline exceeded")?;
        connection.complete_io(&mut stream).map_err(|error| {
            if error
                .get_ref()
                .and_then(|error| error.downcast_ref::<rustls::Error>())
                .is_some_and(|error| matches!(error, rustls::Error::InvalidCertificate(_)))
            {
                "Redis TLS certificate validation failed"
            } else {
                "Redis TLS handshake failed"
            }
        })?;
    }
    Ok(Box::new(rustls::StreamOwned::new(connection, stream)))
}
fn resolve(host: &str, port: u16, deadline: Instant) -> Result<Vec<SocketAddr>, String> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    // OS DNS may block independently of socket timeouts. Do not let it extend this request's deadline.
    let host = host.to_owned();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("memos-redis-dns".into())
        .spawn(move || {
            let result = (host.as_str(), port)
                .to_socket_addrs()
                .map(|addresses| addresses.take(32).collect::<Vec<_>>());
            let _ = sender.send(result);
        })
        .map_err(|_| "Redis name resolution initialization failed")?;
    receiver
        .recv_timeout(remaining(deadline).map_err(|_| "Redis DNS deadline exceeded")?)
        .map_err(|_| "Redis DNS deadline exceeded")?
        .map_err(|_| "Redis name resolution failed".into())
}
fn addresses(
    host: &str,
    port: u16,
    tls: bool,
    guard: &NetworkGuard,
    deadline: Instant,
) -> Result<Vec<SocketAddr>, String> {
    guard
        .check_url(&guarded_url(host, port, tls))
        .map_err(|_| "Redis endpoint blocked by network policy")?;
    let addresses = resolve(host, port, deadline)?;
    if addresses.is_empty() {
        return Err("Redis name resolution returned no addresses".into());
    }
    for address in &addresses {
        guard
            .check_url(&guarded_url(&address.ip().to_string(), address.port(), tls))
            .map_err(|_| "Redis resolved address blocked by policy")?;
    }
    Ok(addresses)
}
fn tcp(
    addresses: &[SocketAddr],
    deadline: Instant,
    io_deadline: Arc<Mutex<Instant>>,
) -> Result<Stream, String> {
    for (index, address) in addresses.iter().enumerate() {
        let budget = remaining(deadline).map_err(|_| "Redis connection deadline exceeded")?;
        let budget = budget.div_f64((addresses.len() - index) as f64);
        if let Ok(socket) = TcpStream::connect_timeout(address, budget.max(Duration::from_nanos(1)))
        {
            return Ok(Box::new(DeadlineStream {
                socket,
                deadline: io_deadline.clone(),
            }));
        }
    }
    Err("Redis connection failed".into())
}
pub(super) fn validate_proxy(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "invalid Redis proxy configuration")?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
        || url
            .port_or_known_default()
            .or_else(|| matches!(url.scheme(), "socks5" | "socks5h").then_some(1080))
            .is_none()
    {
        return Err("unsupported or invalid Redis proxy configuration".into());
    }
    Ok(url)
}
fn credentials(url: &reqwest::Url) -> Result<Option<(String, String)>, String> {
    if url.username().is_empty() && url.password().is_none() {
        return Ok(None);
    }
    let decode = |s: &str| {
        percent_encoding::percent_decode_str(s)
            .decode_utf8()
            .map(|s| s.into_owned())
            .map_err(|_| "invalid Redis proxy credentials".to_owned())
    };
    Ok(Some((
        decode(url.username())?,
        decode(url.password().unwrap_or(""))?,
    )))
}
fn connect_tunnel(stream: &mut Stream, target: &str, proxy: &reqwest::Url) -> Result<(), String> {
    use base64::Engine;
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some((user, password)) = credentials(proxy)? {
        let auth = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        request += &format!("Proxy-Authorization: Basic {auth}\r\n");
    }
    request += "\r\n";
    stream
        .write_all(request.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|_| "Redis proxy CONNECT send failed")?;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 16 * 1024 {
            return Err("Redis proxy response exceeds limit".into());
        }
        let mut byte = [0];
        stream
            .read_exact(&mut byte)
            .map_err(|_| "Redis proxy CONNECT response failed")?;
        header.push(byte[0]);
    }
    let header = std::str::from_utf8(&header).map_err(|_| "invalid Redis proxy response")?;
    let mut line = header.lines().next().unwrap_or("").split_whitespace();
    if !matches!(line.next(), Some("HTTP/1.0" | "HTTP/1.1")) || line.next() != Some("200") {
        return Err("Redis proxy CONNECT refused".into());
    }
    Ok(())
}
fn socks_tunnel(
    stream: &mut Stream,
    target: SocketAddr,
    credentials: Option<(String, String)>,
) -> Result<(), String> {
    let method = if credentials.is_some() { 2 } else { 0 };
    stream
        .write_all(&[5, 1, method])
        .and_then(|_| stream.flush())
        .map_err(|_| "Redis SOCKS greeting failed")?;
    let mut reply = [0; 2];
    stream
        .read_exact(&mut reply)
        .map_err(|_| "Redis SOCKS greeting failed")?;
    if reply != [5, method] {
        return Err("Redis SOCKS authentication method refused".into());
    }
    if let Some((user, password)) = credentials {
        if user.is_empty() || user.len() > 255 || password.len() > 255 {
            return Err("invalid Redis SOCKS credential length".into());
        }
        let mut auth = vec![1, user.len() as u8];
        auth.extend_from_slice(user.as_bytes());
        auth.push(password.len() as u8);
        auth.extend_from_slice(password.as_bytes());
        stream
            .write_all(&auth)
            .and_then(|_| stream.flush())
            .map_err(|_| "Redis SOCKS authentication failed")?;
        stream
            .read_exact(&mut reply)
            .map_err(|_| "Redis SOCKS authentication failed")?;
        if reply != [1, 0] {
            return Err("Redis SOCKS authentication refused".into());
        }
    }
    let mut command = vec![5, 1, 0];
    match target.ip() {
        std::net::IpAddr::V4(ip) => {
            command.push(1);
            command.extend_from_slice(&ip.octets());
        }
        std::net::IpAddr::V6(ip) => {
            command.push(4);
            command.extend_from_slice(&ip.octets());
        }
    }
    command.extend_from_slice(&target.port().to_be_bytes());
    stream
        .write_all(&command)
        .and_then(|_| stream.flush())
        .map_err(|_| "Redis SOCKS CONNECT send failed")?;
    let mut head = [0; 4];
    stream
        .read_exact(&mut head)
        .map_err(|_| "Redis SOCKS CONNECT response failed")?;
    if head[0] != 5 || head[1] != 0 || head[2] != 0 {
        return Err("Redis SOCKS CONNECT refused".into());
    }
    let size = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0];
            stream
                .read_exact(&mut len)
                .map_err(|_| "invalid Redis SOCKS response")?;
            len[0] as usize
        }
        _ => return Err("invalid Redis SOCKS address type".into()),
    };
    let mut rest = vec![0; size + 2];
    stream
        .read_exact(&mut rest)
        .map_err(|_| "Redis SOCKS CONNECT response failed")?;
    Ok(())
}
pub(super) fn open(
    host: &str,
    port: u16,
    ssl: bool,
    guard: &NetworkGuard,
    config: Arc<rustls::ClientConfig>,
    deadline: Instant,
) -> Result<Stream, String> {
    open_renewable(host, port, ssl, guard, config, deadline).map(|(stream, _)| stream)
}
/// Same guarded transport; only callers retaining this handle can renew I/O deadlines.
pub(crate) fn open_renewable(
    host: &str,
    port: u16,
    ssl: bool,
    guard: &NetworkGuard,
    config: Arc<rustls::ClientConfig>,
    deadline: Instant,
) -> Result<(Stream, Arc<Mutex<Instant>>), String> {
    let io_deadline = Arc::new(Mutex::new(deadline));
    let target_addresses = addresses(host, port, ssl, guard, deadline)?;
    let proxy = (!guard.should_bypass_proxy(host))
        .then(|| guard.proxy_for(&guarded_url(host, port, ssl)))
        .flatten();
    let mut stream = if let Some(proxy) = proxy {
        let proxy = validate_proxy(&proxy)?;
        let proxy_host = proxy
            .host_str()
            .ok_or("invalid Redis proxy host")?
            .trim_matches(['[', ']']);
        let proxy_port = proxy.port_or_known_default().unwrap_or(1080);
        let proxy_addresses = addresses(
            proxy_host,
            proxy_port,
            proxy.scheme() == "https",
            guard,
            deadline,
        )?;
        let mut selected = None;
        let mut error = "Redis proxy tunnel failed".to_owned();
        for (index, target) in target_addresses.iter().enumerate() {
            let budget = remaining(deadline)
                .map_err(|_| "Redis proxy deadline exceeded")?
                .div_f64((target_addresses.len() - index) as f64);
            let attempt_deadline = Instant::now()
                .checked_add(budget)
                .ok_or("Redis proxy deadline overflow")?
                .min(deadline);
            let mut stream = match tcp(&proxy_addresses, attempt_deadline, io_deadline.clone()) {
                Ok(stream) => stream,
                Err(failure) => {
                    error = failure;
                    continue;
                }
            };
            if proxy.scheme() == "https" {
                // A certificate failure is terminal; never downgrade or send proxy credentials.
                stream = tls(stream, proxy_host, config.clone(), deadline)?;
            }
            let result = if matches!(proxy.scheme(), "http" | "https") {
                // Pin CONNECT to the locally resolved, policy-checked IP to avoid proxy DNS bypass.
                connect_tunnel(&mut stream, &target.to_string(), &proxy)
            } else {
                // socks5h also pins an address: remote DNS must not evade NetworkGuard checks.
                socks_tunnel(&mut stream, *target, credentials(&proxy)?)
            };
            match result {
                Ok(()) => {
                    selected = Some(stream);
                    break;
                }
                Err(failure) => error = failure,
            }
        }
        selected.ok_or(error)?
    } else {
        tcp(&target_addresses, deadline, io_deadline.clone())?
    };
    if ssl {
        stream = tls(stream, host, config, deadline)?;
    }
    remaining(deadline).map_err(|_| "Redis transport deadline exceeded")?;
    Ok((stream, io_deadline))
}
