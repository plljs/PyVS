//! 仅本机可访问的 Prometheus 指标端点。

use crate::render_prometheus_metrics;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// 指标端点启动错误。
///
/// 错误码占用 poem-telemetry metrics endpoint 子范围 0xP0013011–0xP0013014；
/// `error_code()` 返回稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum MetricsEndpointError {
    #[error("[0xP0013011] metrics endpoint must bind to a loopback address: {0}")]
    NonLoopback(SocketAddr),
    #[error("[0xP0013012] failed to bind metrics endpoint: {0}")]
    Bind(#[source] std::io::Error),
    #[error("[0xP0013013] failed to configure metrics endpoint: {0}")]
    Configure(#[source] std::io::Error),
    #[error("[0xP0013014] failed to spawn metrics endpoint: {0}")]
    Spawn(#[source] std::io::Error),
}

impl MetricsEndpointError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::NonLoopback(_) => "0xP0013011",
            Self::Bind(_) => "0xP0013012",
            Self::Configure(_) => "0xP0013013",
            Self::Spawn(_) => "0xP0013014",
        }
    }
}

/// 后台 Prometheus HTTP/1.1 端点。
pub struct MetricsEndpoint {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl MetricsEndpoint {
    /// 启动端点。为避免意外暴露诊断数据，仅接受 loopback 地址。
    pub fn start(address: SocketAddr) -> Result<Self, MetricsEndpointError> {
        if !address.ip().is_loopback() {
            return Err(MetricsEndpointError::NonLoopback(address));
        }
        let listener = TcpListener::bind(address).map_err(MetricsEndpointError::Bind)?;
        listener
            .set_nonblocking(true)
            .map_err(MetricsEndpointError::Configure)?;
        let address = listener
            .local_addr()
            .map_err(MetricsEndpointError::Configure)?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = std::thread::Builder::new()
            .name("poem-metrics-endpoint".to_string())
            .spawn(move || serve(listener, worker_stop))
            .map_err(MetricsEndpointError::Spawn)?;
        Ok(Self {
            address,
            stop,
            worker: Some(worker),
        })
    }

    /// 返回实际监听地址；端口为零时可用于取得系统分配端口。
    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for MetricsEndpoint {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn serve(listener: TcpListener, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((mut stream, _)) => respond(&mut stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn respond(stream: &mut TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut buffer = [0_u8; 8192];
    let length = match stream.read(&mut buffer) {
        Ok(length) => length,
        Err(_) => return,
    };
    let request = String::from_utf8_lossy(&buffer[..length]);
    let (status, content_type, body) = if request.starts_with("GET /metrics ") {
        (
            "200 OK",
            "text/plain; version=0.0.4; charset=utf-8",
            render_prometheus_metrics(),
        )
    } else {
        (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found\n".to_string(),
        )
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_loopback_bind() {
        let address = "0.0.0.0:0".parse().unwrap();
        assert!(matches!(
            MetricsEndpoint::start(address),
            Err(MetricsEndpointError::NonLoopback(_))
        ));
    }

    #[test]
    fn serves_prometheus_metrics_on_loopback() {
        let endpoint = MetricsEndpoint::start("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut stream = TcpStream::connect(endpoint.address()).unwrap();
        stream
            .write_all(b"GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("poem_query_total"));
    }
}
