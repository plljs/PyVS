//! Guarded AMQP 0-9-1 WebLog publisher. This is not a task scheduler transport.
use crate::memos_redis_gcra::transport;
use poem_sandbox::NetworkGuard;
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
const FRAME_END: u8 = 0xce;
const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_MESSAGE: usize = 8 * 1024 * 1024;
#[derive(Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub virtual_host: String,
    pub exchange: String,
    pub exchange_type: String,
    pub playground_exchange: Option<(String, String)>,
    pub queue: String,
    pub heartbeat: u16,
    pub timeout: Duration,
    pub retry_delay: Duration,
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if self.host.is_empty()
            || self.host.chars().any(char::is_control)
            || self.timeout.is_zero()
            || self.port == 0
        {
            return Err("invalid AMQP endpoint or deadline".into());
        }
        for name in [
            &self.username,
            &self.virtual_host,
            &self.exchange,
            &self.queue,
        ] {
            short(name)?;
        }
        if !matches!(self.exchange_type.as_str(), "fanout" | "direct") {
            return Err("AMQP exchange must be fanout or direct".into());
        }
        if let Some((name, kind)) = &self.playground_exchange {
            short(name)?;
            if !matches!(kind.as_str(), "fanout" | "direct") {
                return Err("invalid playground exchange type".into());
            }
        }
        if self.password.as_bytes().contains(&0) || self.username.as_bytes().contains(&0) {
            return Err("invalid AMQP SASL credential".into());
        }
        Ok(())
    }
    pub fn route<'a>(&'a self, message: &Value) -> (&'a str, &'static str) {
        if message["api_path"] == "/product/chat/stream/playground" {
            if let Some((name, _)) = &self.playground_exchange {
                return (name, "");
            }
        }
        (&self.exchange, "")
    }
}
fn short(value: &str) -> Result<Vec<u8>, String> {
    let len = u8::try_from(value.len()).map_err(|_| "AMQP short string exceeds 255 bytes")?;
    let mut out = vec![len];
    out.extend_from_slice(value.as_bytes());
    Ok(out)
}
fn long(value: &[u8]) -> Result<Vec<u8>, String> {
    let len = u32::try_from(value.len()).map_err(|_| "AMQP long string exceeds limit")?;
    let mut out = len.to_be_bytes().to_vec();
    out.extend_from_slice(value);
    Ok(out)
}
fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, String> {
    Ok(u16::from_be_bytes(
        bytes
            .get(offset..offset + 2)
            .ok_or("AMQP truncated method")?
            .try_into()
            .unwrap(),
    ))
}
fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, String> {
    Ok(u32::from_be_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or("AMQP truncated method")?
            .try_into()
            .unwrap(),
    ))
}
struct Frame {
    kind: u8,
    channel: u16,
    payload: Vec<u8>,
}
struct Amqp {
    stream: transport::Stream,
    deadline: Arc<Mutex<Instant>>,
    timeout: Duration,
    frame_max: usize,
    heartbeat: u16,
    publish_sequence: u64,
    closed: bool,
}
impl Amqp {
    fn renew(&self) {
        *self.deadline.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now() + self.timeout;
    }
    fn send(&mut self, kind: u8, channel: u16, payload: &[u8]) -> Result<(), String> {
        if self.closed {
            return Err("AMQP connection is closed".into());
        }
        if payload.len() + 8 > self.frame_max {
            return Err("AMQP frame exceeds negotiated maximum".into());
        }
        let mut frame = vec![kind];
        frame.extend_from_slice(&channel.to_be_bytes());
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(payload);
        frame.push(FRAME_END);
        self.stream
            .write_all(&frame)
            .and_then(|_| self.stream.flush())
            .map_err(|_| "AMQP frame send failed; broker result may be unknown".into())
    }
    fn method(&mut self, channel: u16, class: u16, method: u16, args: &[u8]) -> Result<(), String> {
        let mut payload = class.to_be_bytes().to_vec();
        payload.extend_from_slice(&method.to_be_bytes());
        payload.extend_from_slice(args);
        self.send(1, channel, &payload)
    }
    fn frame(&mut self) -> Result<Frame, String> {
        loop {
            let mut head = [0; 7];
            self.stream
                .read_exact(&mut head)
                .map_err(|_| "AMQP frame read failed; broker result may be unknown")?;
            let size = u32::from_be_bytes(head[3..7].try_into().unwrap()) as usize;
            if size + 8 > self.frame_max || size > MAX_FRAME {
                return Err("AMQP incoming frame exceeds limit".into());
            }
            let mut body = vec![0; size + 1];
            self.stream
                .read_exact(&mut body)
                .map_err(|_| "AMQP frame payload interrupted")?;
            if body.pop() != Some(FRAME_END) {
                return Err("AMQP invalid frame terminator".into());
            }
            let frame = Frame {
                kind: head[0],
                channel: u16::from_be_bytes(head[1..3].try_into().unwrap()),
                payload: body,
            };
            if frame.kind == 8 {
                if frame.channel != 0 || !frame.payload.is_empty() {
                    return Err("AMQP malformed heartbeat".into());
                }
                continue;
            }
            if frame.kind == 1 && frame.payload.len() >= 4 {
                let pair = (u16_at(&frame.payload, 0)?, u16_at(&frame.payload, 2)?);
                if matches!(pair, (10, 50) | (20, 40)) {
                    let code = u16_at(&frame.payload, 4)?;
                    let _ = self.method(
                        frame.channel,
                        pair.0,
                        if pair.0 == 10 { 51 } else { 41 },
                        &[],
                    );
                    self.closed = true;
                    return Err(format!(
                        "AMQP broker closed {} with code {code}",
                        if pair.0 == 10 {
                            "connection"
                        } else {
                            "channel"
                        }
                    ));
                }
                if pair == (20, 20) {
                    let active = *frame.payload.get(4).ok_or("AMQP flow frame missing")?;
                    self.method(frame.channel, 20, 21, &[active])?;
                    if active & 1 == 0 {
                        return Err("AMQP broker suspended channel flow".into());
                    }
                    continue;
                }
                if pair == (10, 60) {
                    return Err("AMQP connection blocked by broker".into());
                }
                if pair == (10, 61) {
                    continue;
                }
            }
            return Ok(frame);
        }
    }
    fn expect(&mut self, channel: u16, class: u16, method: u16) -> Result<Vec<u8>, String> {
        let frame = self.frame()?;
        if frame.kind != 1
            || frame.channel != channel
            || u16_at(&frame.payload, 0)? != class
            || u16_at(&frame.payload, 2)? != method
        {
            return Err("AMQP unexpected method or channel".into());
        }
        Ok(frame.payload[4..].to_vec())
    }
    fn connect(config: &Config, guard: &NetworkGuard) -> Result<Self, String> {
        config.validate()?;
        let (stream, deadline) = transport::open_renewable(
            &config.host,
            config.port,
            config.port == 5671,
            guard,
            transport::tls_config()?,
            Instant::now() + config.timeout,
        )
        .map_err(|e| format!("AMQP transport: {e}"))?;
        let mut client = Self {
            stream,
            deadline,
            timeout: config.timeout,
            frame_max: MAX_FRAME,
            heartbeat: config.heartbeat,
            publish_sequence: 0,
            closed: false,
        };
        client
            .stream
            .write_all(b"AMQP\0\0\x09\x01")
            .map_err(|_| "AMQP protocol header failed")?;
        let start = client.expect(0, 10, 10)?;
        if start.get(..2) != Some(&[0, 9]) {
            return Err("AMQP server protocol version unsupported".into());
        }
        let table_len = u32_at(&start, 2)? as usize;
        let mechanisms_offset = 6usize
            .checked_add(table_len)
            .ok_or("AMQP start table overflow")?;
        let mechanism_len = u32_at(&start, mechanisms_offset)? as usize;
        let mechanisms = start
            .get(mechanisms_offset + 4..mechanisms_offset + 4 + mechanism_len)
            .ok_or("AMQP mechanisms missing")?;
        if !mechanisms
            .split(|b| *b == b' ')
            .any(|mechanism| mechanism == b"PLAIN")
        {
            return Err("AMQP server does not offer SASL PLAIN".into());
        }
        let mut auth = vec![0];
        auth.extend_from_slice(config.username.as_bytes());
        auth.push(0);
        auth.extend_from_slice(config.password.as_bytes());
        let mut args = vec![0, 0, 0, 0];
        args.extend(short("PLAIN")?);
        args.extend(long(&auth)?);
        args.extend(short("en_US")?);
        client.method(0, 10, 11, &args)?;
        let tune = client.expect(0, 10, 30)?;
        let channel_max = u16_at(&tune, 0)?;
        let frame_max = u32_at(&tune, 2)? as usize;
        let heartbeat = u16_at(&tune, 6)?;
        if frame_max != 0 && frame_max < 4096 {
            return Err("AMQP negotiated frame_max below minimum".into());
        }
        client.frame_max = if frame_max == 0 {
            131072
        } else {
            frame_max.min(131072)
        };
        client.heartbeat = if heartbeat == 0 || config.heartbeat == 0 {
            heartbeat.max(config.heartbeat)
        } else {
            heartbeat.min(config.heartbeat)
        };
        let mut args = channel_max.to_be_bytes().to_vec();
        args.extend_from_slice(&(client.frame_max as u32).to_be_bytes());
        args.extend_from_slice(&client.heartbeat.to_be_bytes());
        client.method(0, 10, 31, &args)?;
        let mut args = short(&config.virtual_host)?;
        args.extend(short("")?);
        args.push(0);
        client.method(0, 10, 40, &args)?;
        client.expect(0, 10, 41)?;
        client.method(1, 20, 10, &short("")?)?;
        client.expect(1, 20, 11)?;
        client.exchange(&config.exchange, &config.exchange_type)?;
        if let Some((name, kind)) = &config.playground_exchange {
            client.exchange(name, kind)?;
        }
        client.queue_declare(&config.queue, false)?;
        let mut args = vec![0, 0];
        args.extend(short(&config.queue)?);
        args.extend(short(&config.exchange)?);
        args.extend(short(&config.queue)?);
        args.push(0);
        args.extend_from_slice(&[0, 0, 0, 0]);
        client.method(1, 50, 20, &args)?;
        client.expect(1, 50, 21)?;
        client.method(1, 85, 10, &[0])?;
        client.expect(1, 85, 11)?;
        Ok(client)
    }
    fn exchange(&mut self, name: &str, kind: &str) -> Result<(), String> {
        let mut args = vec![0, 0];
        args.extend(short(name)?);
        args.extend(short(kind)?);
        args.push(2);
        args.extend_from_slice(&[0, 0, 0, 0]);
        self.method(1, 40, 10, &args)?;
        self.expect(1, 40, 11)?;
        Ok(())
    }
    fn queue_declare(&mut self, name: &str, passive: bool) -> Result<u32, String> {
        let mut args = vec![0, 0];
        args.extend(short(name)?);
        args.push(if passive { 3 } else { 2 });
        args.extend_from_slice(&[0, 0, 0, 0]);
        self.method(1, 50, 10, &args)?;
        let reply = self.expect(1, 50, 11)?;
        let len = *reply.first().ok_or("AMQP queue reply missing")? as usize;
        u32_at(&reply, 1 + len)
    }
    fn content(&mut self) -> Result<Vec<u8>, String> {
        let header = self.frame()?;
        if header.kind != 2
            || header.channel != 1
            || u16_at(&header.payload, 0)? != 60
            || u16_at(&header.payload, 2)? != 0
        {
            return Err("AMQP content header missing".into());
        }
        let length = u64::from_be_bytes(
            header
                .payload
                .get(4..12)
                .ok_or("AMQP body size missing")?
                .try_into()
                .unwrap(),
        );
        if length > MAX_MESSAGE as u64 {
            return Err("AMQP body exceeds limit".into());
        }
        let mut content = Vec::with_capacity(length as usize);
        while content.len() < length as usize {
            let frame = self.frame()?;
            if frame.kind != 3
                || frame.channel != 1
                || frame.payload.is_empty()
                || content.len() + frame.payload.len() > length as usize
            {
                return Err("AMQP body frame invalid".into());
            }
            content.extend(frame.payload);
        }
        Ok(content)
    }
    fn publish(&mut self, config: &Config, message: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(message).map_err(|_| "AMQP event serialization failed")?;
        if body.len() > MAX_MESSAGE {
            return Err("AMQP event exceeds limit".into());
        }
        self.renew();
        let (exchange, key) = config.route(message);
        let mut args = vec![0, 0];
        args.extend(short(exchange)?);
        args.extend(short(key)?);
        args.push(1);
        self.method(1, 60, 40, &args)?;
        self.publish_sequence = self
            .publish_sequence
            .checked_add(1)
            .ok_or("AMQP publish sequence exhausted")?;
        let mut header = vec![0, 60, 0, 0];
        header.extend_from_slice(&(body.len() as u64).to_be_bytes());
        header.extend_from_slice(&0x1000u16.to_be_bytes());
        header.push(2);
        self.send(2, 1, &header)?;
        for chunk in body.chunks(self.frame_max - 8) {
            self.send(3, 1, chunk)?;
        }
        let mut returned = false;
        loop {
            let frame = self.frame()?;
            if frame.kind != 1 || frame.channel != 1 {
                return Err("AMQP confirmation frame invalid".into());
            }
            let pair = (u16_at(&frame.payload, 0)?, u16_at(&frame.payload, 2)?);
            match pair {
                (60, 50) => {
                    returned = true;
                    self.content()?;
                }
                (60, 80) | (60, 120) => {
                    let delivery = u64::from_be_bytes(
                        frame
                            .payload
                            .get(4..12)
                            .ok_or("AMQP confirmation tag missing")?
                            .try_into()
                            .unwrap(),
                    );
                    let multiple = *frame
                        .payload
                        .get(12)
                        .ok_or("AMQP confirmation flags missing")?
                        & 1
                        != 0;
                    if delivery != self.publish_sequence
                        && !(multiple && (delivery == 0 || delivery >= self.publish_sequence))
                    {
                        return Err("AMQP confirmation sequence mismatch".into());
                    }
                    if pair == (60, 120) {
                        return Err("AMQP broker negatively acknowledged publish".into());
                    }
                    if returned {
                        return Err("AMQP mandatory publish returned as unroutable".into());
                    }
                    return Ok(());
                }
                _ => return Err("AMQP unexpected publish response".into()),
            }
        }
    }
    fn get(&mut self, queue: &str) -> Result<Option<Vec<u8>>, String> {
        self.renew();
        let mut args = vec![0, 0];
        args.extend(short(queue)?);
        args.push(0);
        self.method(1, 60, 70, &args)?;
        let frame = self.frame()?;
        if frame.kind != 1 || frame.channel != 1 {
            return Err("AMQP get reply invalid".into());
        }
        match (u16_at(&frame.payload, 0)?, u16_at(&frame.payload, 2)?) {
            (60, 72) => Ok(None),
            (60, 71) => {
                let tag = frame
                    .payload
                    .get(4..12)
                    .ok_or("AMQP get delivery tag missing")?
                    .to_vec();
                let content = self.content()?;
                let mut ack = tag;
                ack.push(0);
                self.method(1, 60, 80, &ack)?;
                Ok(Some(content))
            }
            _ => Err("AMQP unexpected get reply".into()),
        }
    }
    fn heartbeat(&mut self) -> Result<(), String> {
        self.renew();
        self.send(8, 0, &[])
    }
    fn close(&mut self) {
        self.renew();
        let mut args = 200u16.to_be_bytes().to_vec();
        args.extend(short("normal shutdown").unwrap());
        args.extend_from_slice(&[0, 0, 0, 0]);
        let _ = self.method(1, 20, 40, &args);
        let _ = self.expect(1, 20, 41);
        let _ = self.method(0, 10, 50, &args);
        let _ = self.expect(0, 10, 51);
        self.closed = true;
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    Confirmed,
    Dropped { reason: String },
    Buffered { reason: String },
    Unknown,
}
struct Pending {
    message: Value,
    response: Option<mpsc::Sender<PublishOutcome>>,
}
struct Shared {
    pending: Mutex<VecDeque<Pending>>,
    received: Mutex<VecDeque<Vec<u8>>>,
    connected: AtomicBool,
    stop: AtomicBool,
}
enum Command {
    Wake,
    Consume(mpsc::Sender<Result<bool, String>>),
    Size(mpsc::Sender<Result<Option<u32>, String>>),
    Close(mpsc::Sender<()>),
}
struct Inner {
    shared: Arc<Shared>,
    sender: mpsc::SyncSender<Command>,
    timeout: Duration,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        let _ = self.sender.try_send(Command::Wake);
    }
}
#[derive(Clone)]
pub struct Publisher {
    inner: Arc<Inner>,
}
impl Publisher {
    pub fn new(config: Config, guard: NetworkGuard) -> Result<Self, String> {
        config.validate()?;
        // Check the original host before starting background work. Every actual
        // connection also resolves and pins all addresses through NetworkGuard.
        guard
            .check_url(&format!(
                "{}://{}:{}",
                if config.port == 5671 { "https" } else { "http" },
                if config.host.contains(':') {
                    format!("[{}]", config.host)
                } else {
                    config.host.clone()
                },
                config.port
            ))
            .map_err(|_| "AMQP endpoint blocked by policy")?;
        let timeout = config.timeout;
        let (sender, receiver) = mpsc::sync_channel(64);
        let shared = Arc::new(Shared {
            pending: Mutex::new(VecDeque::new()),
            received: Mutex::new(VecDeque::new()),
            connected: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let state = shared.clone();
        std::thread::Builder::new()
            .name("memos-amqp".into())
            .spawn(move || worker(config, guard, state, receiver))
            .map_err(|_| "AMQP worker could not start")?;
        Ok(Self {
            inner: Arc::new(Inner {
                shared,
                sender,
                timeout,
            }),
        })
    }
    pub fn publish(&self, message: Value) -> Result<PublishOutcome, String> {
        if !message.is_object() {
            return Err("AMQP WebLog event must be an object".into());
        }
        if serde_json::to_vec(&message)
            .map_err(|_| "AMQP event serialization failed")?
            .len()
            > MAX_MESSAGE
        {
            return Err("AMQP event exceeds limit".into());
        }
        if self.inner.shared.stop.load(Ordering::Acquire) {
            return Err("AMQP publisher is closed".into());
        }
        let (sender, receiver) = mpsc::channel();
        {
            let mut pending = self
                .inner
                .shared
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if pending.len() == 50 {
                if let Some(mut oldest) = pending.pop_front() {
                    if let Some(response) = oldest.response.take() {
                        let _ = response.send(PublishOutcome::Dropped {
                            reason: "AMQP cache overflow: oldest event dropped".into(),
                        });
                    }
                }
            }
            pending.push_back(Pending {
                message,
                response: Some(sender),
            });
        }
        let _ = self.inner.sender.try_send(Command::Wake);
        Ok(receiver
            .recv_timeout(self.inner.timeout)
            .unwrap_or(PublishOutcome::Unknown))
    }
    pub fn is_connected(&self) -> bool {
        self.inner.shared.connected.load(Ordering::Acquire)
    }
    pub fn pending_count(&self) -> usize {
        self.inner
            .shared
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
    pub fn queue_size(&self) -> Result<Option<u32>, String> {
        let (sender, receiver) = mpsc::channel();
        self.inner
            .sender
            .try_send(Command::Size(sender))
            .map_err(|_| "AMQP command queue busy")?;
        receiver
            .recv_timeout(self.inner.timeout)
            .map_err(|_| "AMQP queue size timed out")?
    }
    pub fn close(&self) -> Result<(), String> {
        let (sender, receiver) = mpsc::channel();
        self.inner
            .sender
            .try_send(Command::Close(sender))
            .map_err(|_| "AMQP close queue busy")?;
        self.inner.shared.stop.store(true, Ordering::Release);
        receiver
            .recv_timeout(self.inner.timeout)
            .map_err(|_| "AMQP close timed out".to_string())
    }
    /// Bounded test consumer, matching the upstream test-only receive cache/ACK.
    pub fn consume_one_for_test(&self) -> Result<bool, String> {
        let (sender, receiver) = mpsc::channel();
        self.inner
            .sender
            .try_send(Command::Consume(sender))
            .map_err(|_| "AMQP consume queue busy")?;
        receiver
            .recv_timeout(self.inner.timeout)
            .map_err(|_| "AMQP consume timed out")?
    }
    pub fn received_messages(&self) -> Vec<Vec<u8>> {
        self.inner
            .shared
            .received
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
            .collect()
    }
}
fn worker(
    config: Config,
    guard: NetworkGuard,
    shared: Arc<Shared>,
    commands: mpsc::Receiver<Command>,
) {
    let mut connection: Option<Amqp> = None;
    let mut retry_at = Instant::now();
    let mut heartbeat_at = Instant::now();
    loop {
        let interval = Duration::from_secs(u64::from(config.heartbeat.max(2)) / 2)
            .min(config.retry_delay.max(Duration::from_millis(100)));
        let command = commands.recv_timeout(interval).ok();
        if let Some(Command::Close(done)) = command {
            if let Some(mut client) = connection.take() {
                client.close();
            }
            shared.connected.store(false, Ordering::Release);
            let _ = done.send(());
            break;
        }
        if shared.stop.load(Ordering::Acquire) {
            if let Some(mut client) = connection.take() {
                client.close();
            }
            shared.connected.store(false, Ordering::Release);
            for command in commands.try_iter() {
                if let Command::Close(done) = command {
                    let _ = done.send(());
                }
            }
            break;
        }
        if let Some(Command::Size(ref response)) = command {
            let result = if config.exchange_type != "direct" {
                Ok(None)
            } else if let Some(client) = connection.as_mut() {
                client.renew();
                client.queue_declare(&config.queue, true).map(Some)
            } else {
                Err("AMQP not connected".into())
            };
            let _ = response.send(result);
        }
        if let Some(Command::Consume(response)) = command {
            let result = if let Some(client) = connection.as_mut() {
                client.get(&config.queue).map(|message| {
                    if let Some(message) = message {
                        let mut received =
                            shared.received.lock().unwrap_or_else(|p| p.into_inner());
                        if received.len() == 10 {
                            received.pop_front();
                        }
                        received.push_back(message);
                        true
                    } else {
                        false
                    }
                })
            } else {
                Err("AMQP not connected".into())
            };
            let _ = response.send(result);
        }
        if connection.is_none() && Instant::now() >= retry_at {
            match Amqp::connect(&config, &guard) {
                Ok(client) => {
                    heartbeat_at = Instant::now()
                        + Duration::from_secs(u64::from(client.heartbeat.max(2)) / 2);
                    connection = Some(client);
                    shared.connected.store(true, Ordering::Release);
                }
                Err(reason) => {
                    let mut queue = shared.pending.lock().unwrap_or_else(|p| p.into_inner());
                    for pending in queue.iter_mut() {
                        if let Some(response) = pending.response.take() {
                            let _ = response.send(PublishOutcome::Buffered {
                                reason: reason.clone(),
                            });
                        }
                    }
                    retry_at = Instant::now() + config.retry_delay;
                }
            }
        }
        if connection.is_none() {
            let mut queue = shared.pending.lock().unwrap_or_else(|p| p.into_inner());
            for pending in queue.iter_mut() {
                if let Some(response) = pending.response.take() {
                    let _ = response.send(PublishOutcome::Buffered {
                        reason: "AMQP reconnect scheduled".into(),
                    });
                }
            }
        }
        let flush_deadline = Instant::now() + config.timeout;
        while connection.is_some()
            && Instant::now() < flush_deadline
            && !shared.stop.load(Ordering::Acquire)
        {
            let Some(mut pending) = shared
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_front()
            else {
                break;
            };
            match connection
                .as_mut()
                .unwrap()
                .publish(&config, &pending.message)
            {
                Ok(()) => {
                    if let Some(response) = pending.response.take() {
                        let _ = response.send(PublishOutcome::Confirmed);
                    }
                }
                Err(reason) => {
                    let mut queue = shared.pending.lock().unwrap_or_else(|p| p.into_inner());
                    if queue.len() == 50 {
                        if let Some(response) = pending.response.take() {
                            let _=response.send(PublishOutcome::Dropped{reason:format!("{reason}; delivery may be uncertain; oldest retry dropped because cache is full")});
                        }
                    } else {
                        if let Some(response) = pending.response.take() {
                            let _ = response.send(PublishOutcome::Buffered { reason });
                        }
                        queue.push_front(pending);
                    }
                    connection = None;
                    shared.connected.store(false, Ordering::Release);
                    retry_at = Instant::now() + config.retry_delay;
                    break;
                }
            }
        }
        if Instant::now() >= heartbeat_at {
            if let Some(client) = connection.as_mut() {
                if client.heartbeat != 0 && client.heartbeat().is_err() {
                    connection = None;
                    shared.connected.store(false, Ordering::Release);
                    retry_at = Instant::now() + config.retry_delay;
                }
            }
            heartbeat_at = Instant::now() + interval;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    fn config(port: u16) -> Config {
        Config {
            host: "127.0.0.1".into(),
            port,
            username: "user".into(),
            password: "test-password".into(),
            virtual_host: "/".into(),
            exchange: "events".into(),
            exchange_type: "fanout".into(),
            playground_exchange: Some(("playground".into(), "fanout".into())),
            queue: "memos-scheduler".into(),
            heartbeat: 2,
            timeout: Duration::from_secs(3),
            retry_delay: Duration::from_secs(60),
        }
    }
    fn guard() -> NetworkGuard {
        NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests()
    }
    fn read(socket: &mut TcpStream) -> Frame {
        let mut h = [0; 7];
        socket.read_exact(&mut h).unwrap();
        let size = u32::from_be_bytes(h[3..7].try_into().unwrap()) as usize;
        assert!(size <= MAX_FRAME);
        let mut payload = vec![0; size + 1];
        socket.read_exact(&mut payload).unwrap();
        assert_eq!(payload.pop(), Some(FRAME_END));
        Frame {
            kind: h[0],
            channel: u16::from_be_bytes(h[1..3].try_into().unwrap()),
            payload,
        }
    }
    fn send(socket: &mut TcpStream, kind: u8, channel: u16, payload: &[u8]) {
        let mut out = vec![kind];
        out.extend(channel.to_be_bytes());
        out.extend((payload.len() as u32).to_be_bytes());
        out.extend(payload);
        out.push(FRAME_END);
        socket.write_all(&out).unwrap();
    }
    fn method(socket: &mut TcpStream, channel: u16, class: u16, method: u16, args: &[u8]) {
        let mut out = class.to_be_bytes().to_vec();
        out.extend(method.to_be_bytes());
        out.extend(args);
        send(socket, 1, channel, &out)
    }
    fn expect(socket: &mut TcpStream, class: u16, method: u16) -> Vec<u8> {
        let frame = read(socket);
        assert_eq!(frame.kind, 1);
        assert_eq!(u16_at(&frame.payload, 0).unwrap(), class);
        assert_eq!(u16_at(&frame.payload, 2).unwrap(), method);
        frame.payload[4..].to_vec()
    }
    fn handshake(socket: &mut TcpStream) {
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut protocol = [0; 8];
        socket.read_exact(&mut protocol).unwrap();
        assert_eq!(&protocol, b"AMQP\0\0\x09\x01");
        let mut start = vec![0, 9, 0, 0, 0, 0];
        start.extend(long(b"PLAIN").unwrap());
        start.extend(long(b"en_US").unwrap());
        method(socket, 0, 10, 10, &start);
        expect(socket, 10, 11);
        let mut tune = 1u16.to_be_bytes().to_vec();
        tune.extend(4096u32.to_be_bytes());
        tune.extend(2u16.to_be_bytes());
        method(socket, 0, 10, 30, &tune);
        let tune = expect(socket, 10, 31);
        assert_eq!(u16_at(&tune, 0).unwrap(), 1);
        assert_eq!(u32_at(&tune, 2).unwrap(), 4096);
        assert_eq!(u16_at(&tune, 6).unwrap(), 2);
        expect(socket, 10, 40);
        method(socket, 0, 10, 41, &[0]);
        expect(socket, 20, 10);
        method(socket, 1, 20, 11, &[0, 0, 0, 0]);
        for name in ["events", "playground"] {
            let declare = expect(socket, 40, 10);
            assert!(declare.windows(name.len()).any(|v| v == name.as_bytes()));
            assert_eq!(declare[declare.len() - 5], 2);
            method(socket, 1, 40, 11, &[]);
        }
        expect(socket, 50, 10);
        let mut declared = short("memos-scheduler").unwrap();
        declared.extend(0u32.to_be_bytes());
        declared.extend(0u32.to_be_bytes());
        method(socket, 1, 50, 11, &declared);
        let bind = expect(socket, 50, 20);
        assert!(
            bind.windows("memos-scheduler".len())
                .any(|v| v == b"memos-scheduler")
        );
        method(socket, 1, 50, 21, &[]);
        expect(socket, 85, 10);
        method(socket, 1, 85, 11, &[]);
    }
    #[test]
    fn actual_amqp_negotiation_frames_confirms_returns_nacks_and_interruption() {
        for outcome in ["ack", "return", "nack", "interrupted"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                handshake(&mut socket);
                let publish = expect(&mut socket, 60, 40);
                assert_eq!(*publish.last().unwrap(), 1);
                assert!(publish.windows(10).any(|v| v == b"playground"));
                let header = read(&mut socket);
                assert_eq!(header.kind, 2);
                assert_eq!(u16_at(&header.payload, 12).unwrap(), 0x1000);
                assert_eq!(header.payload[14], 2);
                let length = u64::from_be_bytes(header.payload[4..12].try_into().unwrap()) as usize;
                let mut content = vec![];
                while content.len() < length {
                    let frame = read(&mut socket);
                    assert_eq!(frame.kind, 3);
                    assert!(frame.payload.len() <= 4088);
                    content.extend(frame.payload);
                }
                let event: Value = serde_json::from_slice(&content).unwrap();
                assert_eq!(event["label"], "add");
                if outcome == "interrupted" {
                    return;
                }
                send(&mut socket, 8, 0, &[]);
                if outcome == "return" {
                    let mut args = 312u16.to_be_bytes().to_vec();
                    args.extend(short("NO_ROUTE").unwrap());
                    args.extend(short("playground").unwrap());
                    args.extend(short("").unwrap());
                    method(&mut socket, 1, 60, 50, &args);
                    send(&mut socket, 2, 1, &header.payload);
                    for chunk in content.chunks(4088) {
                        send(&mut socket, 3, 1, chunk);
                    }
                }
                let mut ack = 1u64.to_be_bytes().to_vec();
                ack.push(0);
                method(
                    &mut socket,
                    1,
                    60,
                    if outcome == "nack" { 120 } else { 80 },
                    &ack,
                );
                if outcome == "ack" {
                    expect(&mut socket, 20, 40);
                    method(&mut socket, 1, 20, 41, &[]);
                    expect(&mut socket, 10, 50);
                    method(&mut socket, 0, 10, 51, &[]);
                }
            });
            let config = config(port);
            let mut client = Amqp::connect(&config, &guard()).unwrap();
            let result=client.publish(&config,&serde_json::json!({"label":"add","api_path":"/product/chat/stream/playground","log_content":"中文".repeat(3000)}));
            match outcome {
                "ack" => {
                    result.unwrap();
                    client.close();
                }
                "return" => assert!(result.unwrap_err().contains("unroutable")),
                "nack" => assert!(result.unwrap_err().contains("negatively acknowledged")),
                "interrupted" => assert!(result.unwrap_err().contains("unknown")),
                _ => unreachable!(),
            }
            server.join().unwrap();
        }
    }
    #[test]
    fn disconnected_cache_drops_oldest_and_preserves_bounded_pending_events() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut config = config(port);
        config.timeout = Duration::from_millis(300);
        let publisher = Publisher::new(config, guard()).unwrap();
        for index in 0..55 {
            let result = publisher
                .publish(serde_json::json!({"label":"add","index":index}))
                .unwrap();
            assert!(!matches!(result, PublishOutcome::Confirmed));
        }
        assert_eq!(publisher.pending_count(), 50);
        let queue = publisher.inner.shared.pending.lock().unwrap();
        assert_eq!(queue.front().unwrap().message["index"], 5);
        assert_eq!(queue.back().unwrap().message["index"], 54);
        drop(queue);
        publisher.close().unwrap();
    }
}

#[cfg(test)]
mod real_broker_tests {
    use super::*;
    fn wait(mut predicate: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !predicate() {
            assert!(Instant::now() < until, "AMQP real acceptance timed out");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn bind(client: &mut Amqp, queue: &str, exchange: &str, key: &str) {
        client.queue_declare(queue, false).unwrap();
        let mut args = vec![0, 0];
        args.extend(short(queue).unwrap());
        args.extend(short(exchange).unwrap());
        args.extend(short(key).unwrap());
        args.push(0);
        args.extend([0, 0, 0, 0]);
        client.method(1, 50, 20, &args).unwrap();
        client.expect(1, 50, 21).unwrap();
    }
    #[test]
    #[ignore = "requires the explicitly started real RabbitMQ acceptance service"]
    fn real_broker_confirms_returns_routes_consumption_and_reconnect() {
        let password_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.memos-services/rabbitmq-linux/password.txt");
        let password = std::fs::read_to_string(password_path)
            .expect("RabbitMQ acceptance secret file missing");
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let mut config = Config {
            host: "127.0.0.1".into(),
            port: 26473,
            username: "memos".into(),
            password: password.trim().into(),
            virtual_host: "/".into(),
            exchange: format!("memos-real-{unique}"),
            exchange_type: "fanout".into(),
            playground_exchange: Some((format!("memos-playground-{unique}"), "fanout".into())),
            queue: format!("memos-real-queue-{unique}"),
            heartbeat: 10,
            timeout: Duration::from_secs(5),
            retry_delay: Duration::from_millis(100),
        };
        let guard =
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests();
        let mut control = Amqp::connect(&config, &guard).unwrap();
        let playground_queue = format!("memos-real-playground-queue-{unique}");
        bind(
            &mut control,
            &playground_queue,
            &config.playground_exchange.as_ref().unwrap().0,
            "",
        );
        let publisher = Publisher::new(config.clone(), guard.clone()).unwrap();
        wait(|| publisher.is_connected());
        assert_eq!(
            publisher
                .publish(serde_json::json!({"label":"add","log_content":"real fanout event"}))
                .unwrap(),
            PublishOutcome::Confirmed
        );
        assert!(publisher.consume_one_for_test().unwrap());
        let received = publisher.received_messages();
        assert_eq!(
            serde_json::from_slice::<Value>(&received[0]).unwrap()["log_content"],
            "real fanout event"
        );
        assert_eq!(publisher.queue_size().unwrap(), None);
        assert_eq!(publisher.publish(serde_json::json!({"label":"answer","api_path":"/product/chat/stream/playground","log_content":"real playground event"})).unwrap(),PublishOutcome::Confirmed);
        assert_eq!(
            serde_json::from_slice::<Value>(&control.get(&playground_queue).unwrap().unwrap())
                .unwrap()["log_content"],
            "real playground event"
        );
        assert!(control.get(&config.queue).unwrap().is_none());
        // Remove the exchange through native AMQP. The publisher's next channel
        // fails, then its reconnect redeclares topology and flushes its cache.
        let mut args = vec![0, 0];
        args.extend(short(&config.exchange).unwrap());
        args.push(0);
        control.method(1, 40, 20, &args).unwrap();
        control.expect(1, 40, 21).unwrap();
        let outcome = publisher
            .publish(serde_json::json!({"label":"mem_update","log_content":"after reconnect"}))
            .unwrap();
        assert!(!matches!(outcome, PublishOutcome::Confirmed));
        wait(|| publisher.is_connected() && publisher.pending_count() == 0);
        assert!(publisher.consume_one_for_test().unwrap());
        assert_eq!(
            serde_json::from_slice::<Value>(&publisher.received_messages()[0]).unwrap()["log_content"],
            "after reconnect"
        );
        publisher.close().unwrap();
        assert!(!publisher.is_connected());
        // Upstream direct publication uses an empty routing key while its own
        // queue binding uses the queue name. Confirm the real broker returns it.
        config.exchange = format!("memos-real-direct-{unique}");
        config.exchange_type = "direct".into();
        config.queue = format!("memos-real-direct-queue-{unique}");
        config.playground_exchange = None;
        let mut direct = Amqp::connect(&config, &guard).unwrap();
        assert!(
            direct
                .publish(&config, &serde_json::json!({"label":"add"}))
                .unwrap_err()
                .contains("unroutable")
        );
        bind(&mut direct, &config.queue, &config.exchange, "");
        direct
            .publish(
                &config,
                &serde_json::json!({"label":"add","log_content":"direct empty route bound"}),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&direct.get(&config.queue).unwrap().unwrap()).unwrap()
                ["log_content"],
            "direct empty route bound"
        );
        direct.close();
        control.close();
    }
}
