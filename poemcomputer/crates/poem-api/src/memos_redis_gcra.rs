//! Guarded Redis GCRA TCP/TLS transport with bounded native proxy tunnels.
use crate::memos_redis_resp::{self, Reply};
#[path = "memos_redis_transport.rs"]
pub(crate) mod transport;
use poem_sandbox::NetworkGuard;
use std::{
    io::{BufReader, Write},
    time::Duration,
};
pub const GCRA_LUA: &str = r#"local interval = tonumber(ARGV[1])
local burst = tonumber(ARGV[2])
local clock = redis.call('TIME')
local now = tonumber(clock[1]) * 1000000 + tonumber(clock[2])
local raw = redis.call('GET', KEYS[1])
local tat = tonumber(raw)
if raw and not tat then return redis.error_reply('Invalid GCRA state') end
tat = tat or now
local wait = tat - (burst - 1) * interval - now
if wait > 0 then return {0, math.ceil(wait)} end
local next_tat = math.max(tat, now) + interval
redis.call('SET', KEYS[1], string.format('%.0f', next_tat), 'PX', math.max(1, math.ceil((next_tat - now) / 1000)))
return {1, 0}"#;
pub struct RedisGcraClient {
    host: String,
    port: u16,
    db: u32,
    username: Option<String>,
    password: Option<String>,
    timeout: Duration,
    guard: NetworkGuard,
    ssl: bool,
    tls_config: std::sync::Arc<rustls::ClientConfig>,
}
/// Policy denials are hard failures even when the Redis service failure mode is open.
pub fn is_policy_denial(error: &str) -> bool {
    matches!(
        error,
        "Redis endpoint blocked by network policy"
            | "Redis proxy endpoint blocked by network policy"
            | "Redis resolved address blocked by policy"
    )
}
pub fn is_security_denial(error: &str) -> bool {
    is_policy_denial(error)
        || matches!(
            error,
            "Redis TLS certificate validation failed"
                | "Redis TLS server name invalid"
                | "Redis TLS initialization failed"
                | "Redis TLS configuration failed"
        )
}
impl RedisGcraClient {
    pub fn new(
        host: String,
        port: u16,
        db: u32,
        username: Option<String>,
        password: Option<String>,
        timeout: Duration,
        ssl: bool,
        guard: NetworkGuard,
    ) -> Result<Self, String> {
        if host.trim().is_empty()
            || host.contains(['/', '@', '?', '#'])
            || port == 0
            || timeout.is_zero()
        {
            return Err("invalid Redis endpoint or timeout".into());
        }
        if username.is_some() && password.is_none() {
            return Err("Redis username requires password".into());
        }
        let client = Self {
            host,
            port,
            db,
            username,
            password,
            timeout,
            guard,
            ssl,
            tls_config: transport::tls_config()?,
        };
        client.check_host()?;
        Ok(client)
    }
    fn check_host(&self) -> Result<(), String> {
        let url = transport::guarded_url(&self.host, self.port, self.ssl);
        self.guard
            .check_url(&url)
            .map_err(|_| "Redis endpoint blocked by network policy")?;
        if !self.guard.should_bypass_proxy(&self.host) {
            if let Some(proxy) = self.guard.proxy_for(&url) {
                let proxy = transport::validate_proxy(&proxy)?;
                self.guard
                    .check_url(&transport::guarded_url(
                        proxy
                            .host_str()
                            .ok_or("invalid Redis proxy host")?
                            .trim_matches(['[', ']']),
                        proxy.port_or_known_default().unwrap_or(1080),
                        proxy.scheme() == "https",
                    ))
                    .map_err(|_| "Redis proxy endpoint blocked by network policy")?;
            }
        }
        Ok(())
    }
    pub fn check(&self, key: &str, interval: u64, burst: u64) -> Result<(bool, u64), String> {
        self.check_with_timeout(key, interval, burst, self.timeout)
    }
    /// Bound one Redis attempt by both the configured socket budget and caller admission budget.
    pub fn check_with_timeout(
        &self,
        key: &str,
        interval: u64,
        burst: u64,
        timeout: Duration,
    ) -> Result<(bool, u64), String> {
        if key.is_empty() || key.len() > 4096 || interval == 0 || burst == 0 {
            return Err("invalid Redis GCRA arguments".into());
        }
        memos_redis_resp::admission(self.execute_command(
            &[
                b"EVAL",
                GCRA_LUA.as_bytes(),
                b"1",
                key.as_bytes(),
                interval.to_string().as_bytes(),
                burst.to_string().as_bytes(),
            ],
            timeout,
        )?)
    }
    /// Execute one bounded command over the same guarded TCP/TLS/proxy transport
    /// used by admission control. Server errors remain structured RESP errors.
    pub fn execute_command(&self, parts: &[&[u8]], timeout: Duration) -> Result<Reply, String> {
        let command = memos_redis_resp::command(parts)?;
        if timeout.is_zero() {
            return Err("invalid Redis command timeout".into());
        }
        self.check_host()?;
        let deadline = std::time::Instant::now()
            .checked_add(self.timeout.min(timeout))
            .ok_or("Redis deadline overflow")?;
        let socket = transport::open(
            &self.host,
            self.port,
            self.ssl,
            &self.guard,
            self.tls_config.clone(),
            deadline,
        )?;
        let mut reader = BufReader::new(socket);
        let send =
            |reader: &mut BufReader<transport::Stream>, parts: &[&[u8]]| -> Result<Reply, String> {
                transport::remaining(deadline).map_err(|_| "Redis command deadline exceeded")?;
                let command = memos_redis_resp::command(parts)?;
                reader
                    .get_mut()
                    .write_all(&command)
                    .and_then(|_| reader.get_mut().flush())
                    .map_err(|_| "Redis command send failed")?;
                memos_redis_resp::read_reply_until(reader, deadline)
            };
        if let Some(password) = &self.password {
            let reply = if let Some(username) = &self.username {
                send(
                    &mut reader,
                    &[b"AUTH", username.as_bytes(), password.as_bytes()],
                )?
            } else {
                send(&mut reader, &[b"AUTH", password.as_bytes()])?
            };
            if reply != Reply::Simple("OK".into()) {
                return Err("Redis authentication failed".into());
            }
        }
        if self.db != 0 {
            if send(&mut reader, &[b"SELECT", self.db.to_string().as_bytes()])?
                != Reply::Simple("OK".into())
            {
                return Err("Redis database selection failed".into());
            }
        }
        reader
            .get_mut()
            .write_all(&command)
            .and_then(|_| reader.get_mut().flush())
            .map_err(|_| "Redis command send failed")?;
        memos_redis_resp::read_reply_until(&mut reader, deadline)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_tcp_auth_select_and_atomic_eval() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let mut commands = Vec::new();
            for reply in [b"+OK\r\n".as_slice(), b"+OK\r\n", b"*2\r\n:0\r\n:123\r\n"] {
                commands.push(memos_redis_resp::read_reply(&mut reader).unwrap());
                reader.get_mut().write_all(reply).unwrap();
            }
            commands
        });
        let client = RedisGcraClient::new(
            "127.0.0.1".into(),
            port,
            2,
            Some("user".into()),
            Some("secret\r\n".into()),
            Duration::from_secs(3),
            false,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        assert_eq!(client.check("quota", 1000, 2).unwrap(), (false, 123));
        let commands = server.join().unwrap();
        let Reply::Array(Some(auth)) = &commands[0] else {
            panic!()
        };
        assert_eq!(auth[2], Reply::Bulk(Some(b"secret\r\n".to_vec())));
        let Reply::Array(Some(eval)) = &commands[2] else {
            panic!()
        };
        assert_eq!(eval[0], Reply::Bulk(Some(b"EVAL".to_vec())));
        assert_eq!(eval[1], Reply::Bulk(Some(GCRA_LUA.as_bytes().to_vec())));
        assert_eq!(eval[3], Reply::Bulk(Some(b"quota".to_vec())));
    }
}
#[cfg(test)]
mod deadline_tests {
    use super::*;
    #[test]
    fn slow_drip_response_cannot_reset_socket_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            memos_redis_resp::read_reply(&mut reader).unwrap();
            for byte in b"*2\r\n:1\r\n:0\r\n" {
                std::thread::sleep(Duration::from_millis(15));
                if reader.get_mut().write_all(&[*byte]).is_err() {
                    break;
                }
            }
        });
        let client = RedisGcraClient::new(
            "127.0.0.1".into(),
            port,
            0,
            None,
            None,
            Duration::from_millis(40),
            false,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert!(client.check("quota", 1000, 1).is_err());
        assert!(started.elapsed() < Duration::from_millis(300));
        server.join().unwrap();
    }
}
#[cfg(test)]
mod tls_tests {
    use super::*;
    use std::sync::Arc;
    fn accept_bounded(listener: std::net::TcpListener) -> Option<std::net::TcpStream> {
        listener.set_nonblocking(true).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    return Some(socket);
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(_) => return None,
            }
        }
    }
    pub(super) fn tls_server() -> (
        u16,
        rustls::pki_types::CertificateDer<'static>,
        std::thread::JoinHandle<Vec<Reply>>,
    ) {
        tls_server_for("localhost")
    }
    pub(super) fn tls_server_for(
        name: &str,
    ) -> (
        u16,
        rustls::pki_types::CertificateDer<'static>,
        std::thread::JoinHandle<Vec<Reply>>,
    ) {
        let expected_sni = name
            .parse::<std::net::IpAddr>()
            .is_err()
            .then(|| name.to_owned());
        let rcgen::CertifiedKey { cert, key_pair } =
            rcgen::generate_simple_self_signed(vec![name.into()]).unwrap();
        let cert = cert.der().clone();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let Some(socket) = accept_bounded(listener) else {
                return Vec::new();
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut reader = BufReader::new(rustls::StreamOwned::new(connection, socket));
            let mut commands = Vec::new();
            for reply in [b"+OK\r\n".as_slice(), b"+OK\r\n", b"*2\r\n:1\r\n:0\r\n"] {
                let Ok(command) = memos_redis_resp::read_reply(&mut reader) else {
                    break;
                };
                commands.push(command);
                assert_eq!(reader.get_ref().conn.server_name(), expected_sni.as_deref());
                reader.get_mut().write_all(reply).unwrap();
                reader.get_mut().flush().unwrap();
            }
            commands
        });
        (port, cert, server)
    }
    pub(super) fn client(host: &str, port: u16, guard: NetworkGuard) -> RedisGcraClient {
        RedisGcraClient::new(
            host.into(),
            port,
            2,
            Some("redis-user".into()),
            Some("redis-secret".into()),
            Duration::from_secs(3),
            true,
            guard,
        )
        .unwrap()
    }
    pub(super) fn guard() -> NetworkGuard {
        NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
    }
    #[test]
    fn actual_tls_certificate_validation_precedes_auth_select_eval() {
        for (host, trust, success) in [
            ("localhost", true, true),
            ("localhost", false, false),
            ("127.0.0.1", true, false),
        ] {
            let (port, cert, server) = tls_server();
            let mut client = client(host, port, guard());
            if trust {
                client.tls_config = transport::test_tls_config(vec![cert]);
            }
            let result = client.check("secure-quota", 1000, 2);
            let commands = server.join().unwrap();
            if success {
                assert_eq!(result.unwrap(), (true, 0));
                assert_eq!(commands.len(), 3);
                assert_eq!(
                    commands[0],
                    Reply::Array(Some(vec![
                        Reply::Bulk(Some(b"AUTH".to_vec())),
                        Reply::Bulk(Some(b"redis-user".to_vec())),
                        Reply::Bulk(Some(b"redis-secret".to_vec()))
                    ]))
                );
                assert_eq!(
                    commands[1],
                    Reply::Array(Some(vec![
                        Reply::Bulk(Some(b"SELECT".to_vec())),
                        Reply::Bulk(Some(b"2".to_vec()))
                    ]))
                );
                let Reply::Array(Some(eval)) = &commands[2] else {
                    panic!()
                };
                assert_eq!(eval[0], Reply::Bulk(Some(b"EVAL".to_vec())));
                assert_eq!(eval[3], Reply::Bulk(Some(b"secure-quota".to_vec())));
            } else {
                let error = result.unwrap_err();
                assert!(error.contains("certificate validation"), "{error}");
                assert!(is_security_denial(&error));
                assert!(!error.contains("redis-secret"));
                assert!(
                    commands.is_empty(),
                    "authentication reached an unverified TLS server"
                );
            }
        }
    }
    #[test]
    fn tls_handshake_consumes_the_same_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let Some(_socket) = accept_bounded(listener) else {
                return;
            };
            std::thread::sleep(Duration::from_millis(200));
        });
        let mut client = client("localhost", port, guard());
        client.timeout = Duration::from_millis(50);
        let started = std::time::Instant::now();
        assert!(client.check("quota", 1000, 1).is_err());
        assert!(started.elapsed() < Duration::from_millis(350));
        server.join().unwrap();
    }
}
#[cfg(test)]
mod proxy_tests {
    use super::*;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    fn read_header(stream: &mut impl Read) -> String {
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
            assert!(header.len() < 16 * 1024);
        }
        String::from_utf8(header).unwrap()
    }
    fn establish(stream: &mut (impl Read + Write)) -> TcpStream {
        let header = read_header(stream);
        let target = header
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap();
        assert!(
            target.parse::<std::net::SocketAddr>().is_ok(),
            "CONNECT must pin a checked IP"
        );
        assert!(header.contains("Proxy-Authorization: Basic cHJveHktdXNlcjpwQHNz"));
        assert!(!header.contains("redis-secret"));
        let target = TcpStream::connect(target).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .unwrap();
        stream.flush().unwrap();
        target
    }
    fn relay(mut client: impl Read + Write, mut target: TcpStream) {
        target
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        target
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        let mut buffer = [0; 16384];
        while std::time::Instant::now() < until {
            match client.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if target.write_all(&buffer[..count]).is_err() {
                        break;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
            match target.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if client
                        .write_all(&buffer[..count])
                        .and_then(|_| client.flush())
                        .is_err()
                    {
                        break;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
    }
    #[test]
    fn actual_http_and_https_connect_tunnel_carry_verified_redis_tls() {
        for secure_proxy in [false, true] {
            let (target_port, target_cert, redis) = super::tls_tests::tls_server_for("127.0.0.1");
            let rcgen::CertifiedKey { cert, key_pair } =
                rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
            let proxy_cert = cert.der().clone();
            let proxy_config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![proxy_cert.clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
            )
            .unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let proxy_port = listener.local_addr().unwrap().port();
            let proxy = std::thread::spawn(move || {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                if secure_proxy {
                    let mut stream = rustls::StreamOwned::new(
                        rustls::ServerConnection::new(Arc::new(proxy_config)).unwrap(),
                        socket,
                    );
                    let target = establish(&mut stream);
                    stream
                        .sock
                        .set_read_timeout(Some(Duration::from_millis(10)))
                        .unwrap();
                    relay(stream, target);
                } else {
                    let mut socket = socket;
                    let target = establish(&mut socket);
                    socket
                        .set_read_timeout(Some(Duration::from_millis(10)))
                        .unwrap();
                    relay(socket, target);
                }
            });
            let proxy_url = format!(
                "{}://proxy-user:p%40ss@127.0.0.1:{proxy_port}",
                if secure_proxy { "https" } else { "http" }
            );
            let guard = super::tls_tests::guard()
                .with_proxy(poem_sandbox::ProxyConfig::new().with_https(proxy_url));
            let mut client = super::tls_tests::client("127.0.0.1", target_port, guard);
            // Two local roots are injected only inside cfg(test); production uses standard trust anchors.
            client.tls_config = transport::test_tls_config(vec![target_cert, proxy_cert]);
            client.timeout = Duration::from_secs(8);
            assert_eq!(
                client
                    .check("quota", 1000, 2)
                    .unwrap_or_else(|error| panic!("secure_proxy={secure_proxy}: {error}")),
                (true, 0)
            );
            assert_eq!(redis.join().unwrap().len(), 3);
            proxy.join().unwrap();
        }
    }
    #[test]
    fn actual_socks_auth_and_pinned_target_carry_redis_tls() {
        for scheme in ["socks5", "socks5h"] {
            let (target_port, cert, redis) = super::tls_tests::tls_server_for("127.0.0.1");
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let proxy_port = listener.local_addr().unwrap().port();
            let proxy = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut greeting = [0; 3];
                socket.read_exact(&mut greeting).unwrap();
                assert_eq!(greeting, [5, 1, 2]);
                socket.write_all(&[5, 2]).unwrap();
                let mut auth = [0; 2];
                socket.read_exact(&mut auth).unwrap();
                assert_eq!(auth, [1, 10]);
                let mut user = vec![0; auth[1] as usize];
                socket.read_exact(&mut user).unwrap();
                assert_eq!(user, b"proxy-user");
                let mut len = [0];
                socket.read_exact(&mut len).unwrap();
                let mut password = vec![0; len[0] as usize];
                socket.read_exact(&mut password).unwrap();
                assert_eq!(password, b"p@ss");
                socket.write_all(&[1, 0]).unwrap();
                let mut connect = [0; 4];
                socket.read_exact(&mut connect).unwrap();
                assert_eq!(connect[..3], [5, 1, 0]);
                let ip = match connect[3] {
                    1 => {
                        let mut ip = [0; 4];
                        socket.read_exact(&mut ip).unwrap();
                        std::net::IpAddr::V4(ip.into())
                    }
                    4 => {
                        let mut ip = [0; 16];
                        socket.read_exact(&mut ip).unwrap();
                        std::net::IpAddr::V6(ip.into())
                    }
                    _ => panic!("SOCKS must pin a checked IP"),
                };
                let mut port = [0; 2];
                socket.read_exact(&mut port).unwrap();
                let target =
                    TcpStream::connect(std::net::SocketAddr::new(ip, u16::from_be_bytes(port)))
                        .unwrap();
                socket.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_millis(10)))
                    .unwrap();
                relay(socket, target);
            });
            let guard =
                super::tls_tests::guard().with_proxy(poem_sandbox::ProxyConfig::new().with_https(
                    format!("{scheme}://proxy-user:p%40ss@127.0.0.1:{proxy_port}"),
                ));
            let mut client = super::tls_tests::client("127.0.0.1", target_port, guard);
            // Redis TLS validates the configured identity independently of the pinned proxy destination.
            client.tls_config = transport::test_tls_config(vec![cert]);
            assert_eq!(client.check("quota", 1000, 2).unwrap(), (true, 0));
            assert_eq!(redis.join().unwrap().len(), 3);
            proxy.join().unwrap();
        }
    }
    #[test]
    fn proxy_certificate_rejection_never_sends_connect_credentials() {
        let (port, _, proxy) = super::tls_tests::tls_server();
        let guard = super::tls_tests::guard().with_proxy(
            poem_sandbox::ProxyConfig::new()
                .with_http(format!("https://proxy-user:proxy-secret@127.0.0.1:{port}")),
        );
        let client = RedisGcraClient::new(
            "127.0.0.1".into(),
            9,
            0,
            None,
            Some("redis-secret".into()),
            Duration::from_secs(3),
            false,
            guard,
        )
        .unwrap();
        let error = client.check("quota", 1000, 1).unwrap_err();
        assert!(error.contains("certificate validation"));
        assert!(is_security_denial(&error));
        assert!(!error.contains("proxy-secret"));
        assert!(!error.contains("redis-secret"));
        assert!(proxy.join().unwrap().is_empty());
    }
    #[test]
    fn connect_refusal_and_slow_headers_are_bounded_and_never_send_redis_auth() {
        for slow in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let proxy = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let header = read_header(&mut socket);
                assert!(!header.contains("redis-secret"));
                if slow {
                    for byte in b"HTTP/1.1 200 Tunnel\r\n\r\n" {
                        std::thread::sleep(Duration::from_millis(10));
                        if socket.write_all(&[*byte]).is_err() {
                            break;
                        }
                    }
                } else {
                    socket
                        .write_all(b"HTTP/1.1 407 Proxy auth required\r\n\r\n")
                        .unwrap();
                    let mut bytes = [0; 128];
                    assert_eq!(socket.read(&mut bytes).unwrap_or(0), 0);
                }
            });
            let guard = super::tls_tests::guard().with_proxy(
                poem_sandbox::ProxyConfig::new().with_http(format!("http://127.0.0.1:{port}")),
            );
            let client = RedisGcraClient::new(
                "127.0.0.1".into(),
                9,
                0,
                None,
                Some("redis-secret".into()),
                Duration::from_millis(if slow { 45 } else { 1000 }),
                false,
                guard,
            )
            .unwrap();
            let started = std::time::Instant::now();
            let error = client.check("quota", 1000, 1).unwrap_err();
            assert!(!error.contains("redis-secret"));
            if slow {
                assert!(started.elapsed() < Duration::from_millis(300));
            } else {
                assert!(error.contains("CONNECT refused"));
            }
            proxy.join().unwrap();
        }
    }
    #[test]
    fn no_proxy_preserves_direct_redis_and_proxy_policy_cannot_be_bypassed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket);
            let reply = memos_redis_resp::read_reply(&mut reader).unwrap();
            let Reply::Array(Some(parts)) = reply else {
                panic!()
            };
            assert_eq!(parts[0], Reply::Bulk(Some(b"EVAL".to_vec())));
            reader.get_mut().write_all(b"*2\r\n:1\r\n:0\r\n").unwrap();
        });
        let proxy = poem_sandbox::ProxyConfig::new()
            .with_http("http://127.0.0.1:1")
            .no_proxy("127.0.0.1");
        let client = RedisGcraClient::new(
            "127.0.0.1".into(),
            port,
            0,
            None,
            None,
            Duration::from_secs(2),
            false,
            super::tls_tests::guard().with_proxy(proxy),
        )
        .unwrap();
        assert_eq!(client.check("quota", 1000, 1).unwrap(), (true, 0));
        server.join().unwrap();
        let mut guard = super::tls_tests::guard()
            .with_proxy(poem_sandbox::ProxyConfig::new().with_http("http://blocked.example:8080"));
        guard.block_domain("blocked.example");
        let error = RedisGcraClient::new(
            "127.0.0.1".into(),
            port,
            0,
            None,
            None,
            Duration::from_secs(2),
            false,
            guard,
        )
        .err()
        .unwrap();
        assert!(is_policy_denial(&error));
    }
}
