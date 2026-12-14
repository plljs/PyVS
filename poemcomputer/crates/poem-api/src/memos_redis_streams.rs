//! Native Redis Streams consumer groups over the guarded, deadline-bound Redis transport.
#[cfg(test)]
#[path = "memos_redis_acceptance.rs"]
mod acceptance;
use crate::memos_redis_gcra::RedisGcraClient;
use crate::memos_redis_resp::Reply;
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
#[path = "memos_redis_stream_status.rs"]
mod task_status;

// XPENDING and XACK must be atomic. A consumer that lost ownership through
// reclaim must never acknowledge another consumer's in-flight execution.
const ACK_LUA: &str = "local p=redis.call('XPENDING',KEYS[1],ARGV[1],ARGV[3],ARGV[3],1); if #p==0 or p[1][2]~=ARGV[2] then return 0 end; return redis.call('XACK',KEYS[1],ARGV[1],ARGV[3])";
const RENEW_LUA: &str = "local p=redis.call('XPENDING',KEYS[1],ARGV[1],ARGV[3],ARGV[3],1); if #p==0 or p[1][2]~=ARGV[2] then return {} end; redis.call('XCLAIM',KEYS[1],ARGV[1],ARGV[2],0,ARGV[3],'JUSTID'); return redis.call('XRANGE',KEYS[1],ARGV[3],ARGV[3])";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamMessage {
    pub id: String,
    pub fields: BTreeMap<String, String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReclaimedMessages {
    pub next_cursor: String,
    pub messages: Vec<StreamMessage>,
    pub deleted_ids: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StreamQueueSnapshot {
    pub stream_key: String,
    pub group_exists: bool,
    pub stream_length: u64,
    pub pending: u64,
    pub undelivered: u64,
    pub delayed_retries: u64,
    pub due_retries: u64,
}
// Read all counters in one read-only script. Redis 7+ exposes group lag;
// Redis 6.2 uses a bounded scan after last-delivered-id (excluding tombstones).
const QUEUE_SNAPSHOT_LUA: &str = r#"
local st=redis.call('TYPE',KEYS[1]).ok; local rt=redis.call('TYPE',KEYS[2]).ok
if st~='none' and st~='stream' then error('invalid scheduler stream type') end
if rt~='none' and rt~='zset' then error('invalid scheduler retry type') end
local retries=redis.call('ZCARD',KEYS[2]); local now=redis.call('TIME')[1]
local due=redis.call('ZCOUNT',KEYS[2],'-inf',now)
if st=='none' then return {0,0,0,0,retries,due} end
local len=redis.call('XLEN',KEYS[1]); local pending=0; local unread=len; local exists=0
for _,g in ipairs(redis.call('XINFO','GROUPS',KEYS[1])) do
 local fields={}; for i=1,#g,2 do fields[g[i]]=g[i+1] end
 if fields.name==ARGV[1] then
  exists=1; pending=fields.pending; local last=fields['last-delivered-id']
  if type(fields.lag)=='number' and fields.lag>=0 then unread=fields.lag
  elseif last=='0-0' then unread=len
  else
   unread=0; local cursor='('..last
   while true do
    local rows=redis.call('XRANGE',KEYS[1],cursor,'+','COUNT',1000)
    unread=unread+#rows
    if unread>100000 then error('Redis 6.2 unread statistics exceed scan budget') end
    if #rows<1000 then break end
    cursor='('..rows[#rows][1]
   end
  end
  break
 end
end
return {exists,len,pending,unread,retries,due}
"#;

pub struct RedisStreamsQueue {
    client: Arc<RedisGcraClient>,
    stream: String,
    group: String,
    timeout: Duration,
    tracking: Option<task_status::TrackingKeys>,
}
impl RedisStreamsQueue {
    pub fn new(
        client: Arc<RedisGcraClient>,
        stream: String,
        group: String,
        timeout: Duration,
    ) -> Result<Self, String> {
        identifier(&stream)?;
        identifier(&group)?;
        if timeout.is_zero() {
            return Err("invalid Redis stream timeout".into());
        }
        Ok(Self {
            client,
            stream,
            group,
            timeout,
            tracking: None,
        })
    }
    pub fn stream(&self) -> &str {
        &self.stream
    }
    /// Read real stream/group/retry counters without creating groups or moving
    /// deliveries. Missing streams/groups are valid empty/unstarted queues.
    pub fn queue_snapshot(&self) -> Result<StreamQueueSnapshot, String> {
        let retries = format!("{}:retries", self.stream);
        let values = array(self.execute(
            &[
                b"EVAL",
                QUEUE_SNAPSHOT_LUA.as_bytes(),
                b"2",
                self.stream.as_bytes(),
                retries.as_bytes(),
                self.group.as_bytes(),
            ],
            self.deadline()?,
        )?)?;
        if values.len() != 6 {
            return Err("invalid Redis queue statistics".into());
        }
        let values: Vec<u64> = values
            .into_iter()
            .map(|value| match value {
                Reply::Integer(value) => {
                    u64::try_from(value).map_err(|_| "negative Redis queue statistic".to_owned())
                }
                _ => Err("invalid Redis queue statistic type".into()),
            })
            .collect::<Result<_, String>>()?;
        if values[0] > 1 || values[5] > values[4] {
            return Err("inconsistent Redis queue statistics".into());
        }
        Ok(StreamQueueSnapshot {
            stream_key: self.stream.clone(),
            group_exists: values[0] == 1,
            stream_length: values[1],
            pending: values[2],
            undelivered: values[3],
            delayed_retries: values[4],
            due_retries: values[5],
        })
    }
    fn execute(&self, parts: &[&[u8]], deadline: Instant) -> Result<Reply, String> {
        let budget = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or("Redis stream deadline exceeded")?;
        self.client.execute_command(parts, budget)
    }
    fn deadline(&self) -> Result<Instant, String> {
        Instant::now()
            .checked_add(self.timeout)
            .ok_or("Redis stream deadline overflow".into())
    }
    fn ensure_group(&self, deadline: Instant) -> Result<(), String> {
        match self.execute(
            &[
                b"XGROUP",
                b"CREATE",
                self.stream.as_bytes(),
                self.group.as_bytes(),
                b"0",
                b"MKSTREAM",
            ],
            deadline,
        )? {
            Reply::Simple(v) if v == "OK" => Ok(()),
            Reply::Error(v) if v.starts_with("BUSYGROUP ") => Ok(()),
            _ => Err("Redis stream group creation failed".into()),
        }
    }
    pub fn enqueue(&self, fields: &BTreeMap<String, String>) -> Result<String, String> {
        if self.tracking.is_some() {
            return self.enqueue_tracked(fields);
        }
        if fields.is_empty() || fields.len() > 500 {
            return Err("invalid Redis stream field count".into());
        }
        let mut parts = vec![b"XADD".as_slice(), self.stream.as_bytes(), b"*"];
        for (key, value) in fields {
            if key.is_empty() {
                return Err("empty Redis stream field".into());
            }
            parts.push(key.as_bytes());
            parts.push(value.as_bytes());
        }
        let id = string(self.execute(&parts, self.deadline()?)?)?;
        stream_id(&id)?;
        Ok(id)
    }
    /// Nonblocking bounded read. Each claim must use a fresh consumer token.
    /// No BLOCK 0 command is emitted, so shutdown cannot wait indefinitely.
    pub fn claim(&self, consumer: &str, count: usize) -> Result<Vec<StreamMessage>, String> {
        identifier(consumer)?;
        batch(count)?;
        let deadline = self.deadline()?;
        self.promote_retries(count, deadline)?;
        self.ensure_group(deadline)?;
        let reply = self.execute(
            &[
                b"XREADGROUP",
                b"GROUP",
                self.group.as_bytes(),
                consumer.as_bytes(),
                b"COUNT",
                count.to_string().as_bytes(),
                b"STREAMS",
                self.stream.as_bytes(),
                b">",
            ],
            deadline,
        )?;
        match reply {
            Reply::Array(None) => Ok(vec![]),
            Reply::Array(Some(streams)) => {
                let mut messages = vec![];
                for stream in streams {
                    let mut tuple = array(stream)?.into_iter();
                    if string(tuple.next().ok_or("missing Redis stream name")?)? != self.stream {
                        return Err("unexpected Redis stream".into());
                    }
                    messages.extend(decode_messages(
                        tuple.next().ok_or("missing Redis stream entries")?,
                    )?);
                    if tuple.next().is_some() {
                        return Err("invalid Redis stream tuple".into());
                    }
                }
                if messages.len() > count {
                    return Err("Redis stream batch exceeds request".into());
                }
                self.mark_started(messages, consumer, deadline)
            }
            _ => Err("Redis stream read failed".into()),
        }
    }
    pub fn acknowledge(&self, id: &str, consumer: &str) -> Result<bool, String> {
        stream_id(id)?;
        identifier(consumer)?;
        if self.tracking.is_some() {
            return self.finish_tracked(id, consumer, None);
        }
        match self.execute(
            &[
                b"EVAL",
                ACK_LUA.as_bytes(),
                b"1",
                self.stream.as_bytes(),
                self.group.as_bytes(),
                consumer.as_bytes(),
                id.as_bytes(),
            ],
            self.deadline()?,
        )? {
            Reply::Integer(0) => Ok(false),
            Reply::Integer(1) => Ok(true),
            _ => Err("Redis stream acknowledgement failed".into()),
        }
    }
    /// Atomically renew only the current consumer's lease and return the stored
    /// immutable payload for validation before a handler executes side effects.
    pub fn renew(&self, id: &str, consumer: &str) -> Result<Option<StreamMessage>, String> {
        stream_id(id)?;
        identifier(consumer)?;
        let messages = decode_messages(self.execute(
            &[
                b"EVAL",
                RENEW_LUA.as_bytes(),
                b"1",
                self.stream.as_bytes(),
                self.group.as_bytes(),
                consumer.as_bytes(),
                id.as_bytes(),
            ],
            self.deadline()?,
        )?)?;
        match messages.len() {
            0 => Ok(None),
            1 if messages[0].id == id => Ok(messages.into_iter().next()),
            _ => Err("invalid Redis renewal response".into()),
        }
    }
    /// Redis 6.2+ pending lease recovery. The cursor must be carried between
    /// passes; restarting every scan at 0-0 can starve later pending records.
    pub fn reclaim(
        &self,
        consumer: &str,
        min_idle: Duration,
        cursor: &str,
        count: usize,
    ) -> Result<ReclaimedMessages, String> {
        identifier(consumer)?;
        stream_id(cursor)?;
        batch(count)?;
        let idle =
            u64::try_from(min_idle.as_millis()).map_err(|_| "Redis idle timeout overflow")?;
        if idle == 0 {
            return Err("Redis reclaim requires positive idle time".into());
        }
        let deadline = self.deadline()?;
        self.ensure_group(deadline)?;
        let values = array(self.execute(
            &[
                b"XAUTOCLAIM",
                self.stream.as_bytes(),
                self.group.as_bytes(),
                consumer.as_bytes(),
                idle.to_string().as_bytes(),
                cursor.as_bytes(),
                b"COUNT",
                count.to_string().as_bytes(),
            ],
            deadline,
        )?)?;
        if !(2..=3).contains(&values.len()) {
            return Err("invalid Redis reclaim response".into());
        }
        let mut values = values.into_iter();
        let next_cursor = string(values.next().unwrap())?;
        stream_id(&next_cursor)?;
        let messages = decode_messages(values.next().unwrap())?;
        if messages.len() > count {
            return Err("Redis reclaim batch exceeds request".into());
        }
        let deleted_ids = values
            .next()
            .map(array)
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .map(|value| {
                let id = string(value)?;
                stream_id(&id)?;
                Ok(id)
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(ReclaimedMessages {
            next_cursor,
            messages: self.mark_started(messages, consumer, deadline)?,
            deleted_ids,
        })
    }
}
fn identifier(value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        Err("invalid Redis stream identifier".into())
    } else {
        Ok(())
    }
}
fn stream_id(value: &str) -> Result<(), String> {
    if value.split_once('-').is_some_and(|(a, b)| {
        !a.is_empty() && !b.is_empty() && a.parse::<u64>().is_ok() && b.parse::<u64>().is_ok()
    }) {
        Ok(())
    } else {
        Err("invalid Redis stream ID".into())
    }
}
fn batch(count: usize) -> Result<(), String> {
    if count == 0 || count > 1000 {
        Err("invalid Redis stream batch".into())
    } else {
        Ok(())
    }
}
fn string(value: Reply) -> Result<String, String> {
    match value {
        Reply::Bulk(Some(bytes)) => {
            String::from_utf8(bytes).map_err(|_| "invalid Redis UTF-8".into())
        }
        _ => Err("invalid Redis string response".into()),
    }
}
fn array(value: Reply) -> Result<Vec<Reply>, String> {
    match value {
        Reply::Array(Some(values)) => Ok(values),
        _ => Err("invalid Redis array response".into()),
    }
}
fn decode_messages(value: Reply) -> Result<Vec<StreamMessage>, String> {
    array(value)?
        .into_iter()
        .map(|entry| {
            let mut tuple = array(entry)?.into_iter();
            let id = string(tuple.next().ok_or("missing Redis message ID")?)?;
            stream_id(&id)?;
            let fields = array(tuple.next().ok_or("missing Redis message fields")?)?;
            if tuple.next().is_some() || fields.len() % 2 != 0 {
                return Err("invalid Redis message tuple".into());
            }
            let mut fields_iter = fields.into_iter();
            let mut fields = BTreeMap::new();
            while let Some(key) = fields_iter.next() {
                let key = string(key)?;
                if fields
                    .insert(key, string(fields_iter.next().unwrap())?)
                    .is_some()
                {
                    return Err("duplicate Redis stream field".into());
                }
            }
            Ok(StreamMessage { id, fields })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos_redis_resp;
    use std::io::{BufReader, Write};
    fn bulk(value: &str) -> Vec<u8> {
        format!("${}\r\n{}\r\n", value.len(), value).into_bytes()
    }
    fn client(port: u16, timeout: Duration) -> Arc<RedisGcraClient> {
        Arc::new(
            RedisGcraClient::new(
                "127.0.0.1".into(),
                port,
                0,
                None,
                None,
                timeout,
                false,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
            )
            .unwrap(),
        )
    }
    fn command(reply: Reply) -> Vec<String> {
        array(reply)
            .unwrap()
            .into_iter()
            .map(|v| string(v).unwrap())
            .collect()
    }
    #[test]
    fn actual_tcp_stream_enqueue_claim_reclaim_and_fenced_ack_protocol() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let entry = [
                b"*2\r\n".to_vec(),
                bulk("10-0"),
                b"*2\r\n".to_vec(),
                bulk("content"),
                bulk("记忆"),
            ]
            .concat();
            let read = [
                b"*1\r\n*2\r\n".to_vec(),
                bulk("tasks"),
                b"*1\r\n".to_vec(),
                entry.clone(),
            ]
            .concat();
            let reclaim = [
                b"*3\r\n".to_vec(),
                bulk("0-0"),
                b"*1\r\n".to_vec(),
                entry.clone(),
                b"*1\r\n".to_vec(),
                bulk("9-0"),
            ]
            .concat();
            let replies = vec![
                bulk("10-0"),
                b"+OK\r\n".to_vec(),
                read,
                b":0\r\n".to_vec(),
                b"-BUSYGROUP Consumer Group name already exists\r\n".to_vec(),
                reclaim,
                [b"*1\r\n".to_vec(), entry].concat(),
                b":1\r\n".to_vec(),
            ];
            let mut commands = vec![];
            for response in replies {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                commands.push(command(memos_redis_resp::read_reply(&mut reader).unwrap()));
                reader.get_mut().write_all(&response).unwrap();
            }
            commands
        });
        let queue = RedisStreamsQueue::new(
            client(port, Duration::from_secs(2)),
            "tasks".into(),
            "workers".into(),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(
            queue
                .enqueue(&BTreeMap::from([("content".into(), "记忆".into())]))
                .unwrap(),
            "10-0"
        );
        assert_eq!(
            queue.claim("lease-one", 2).unwrap()[0].fields["content"],
            "记忆"
        );
        assert!(!queue.acknowledge("10-0", "stale-lease").unwrap());
        let reclaimed = queue
            .reclaim("lease-two", Duration::from_secs(30), "0-0", 2)
            .unwrap();
        assert_eq!(reclaimed.next_cursor, "0-0");
        assert_eq!(reclaimed.deleted_ids, vec!["9-0"]);
        assert_eq!(
            queue.renew("10-0", "lease-two").unwrap().unwrap().fields["content"],
            "记忆"
        );
        assert!(queue.acknowledge("10-0", "lease-two").unwrap());
        let commands = server.join().unwrap();
        assert_eq!(commands[0], vec!["XADD", "tasks", "*", "content", "记忆"]);
        assert_eq!(
            commands[1],
            vec!["XGROUP", "CREATE", "tasks", "workers", "0", "MKSTREAM"]
        );
        assert_eq!(
            commands[2],
            vec![
                "XREADGROUP",
                "GROUP",
                "workers",
                "lease-one",
                "COUNT",
                "2",
                "STREAMS",
                "tasks",
                ">"
            ]
        );
        assert_eq!(
            commands[3],
            vec![
                "EVAL",
                ACK_LUA,
                "1",
                "tasks",
                "workers",
                "stale-lease",
                "10-0"
            ]
        );
        assert_eq!(
            commands[5],
            vec![
                "XAUTOCLAIM",
                "tasks",
                "workers",
                "lease-two",
                "30000",
                "0-0",
                "COUNT",
                "2"
            ]
        );
        assert_eq!(commands[6][1], RENEW_LUA);
        assert_eq!(commands[7][5], "lease-two");
    }
    #[test]
    fn shared_group_and_read_deadline_and_malformed_messages_are_bounded() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket);
            memos_redis_resp::read_reply(&mut reader).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            reader.get_mut().write_all(b"+OK\r\n").unwrap();
            let (socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket);
            memos_redis_resp::read_reply(&mut reader).unwrap();
            std::thread::sleep(Duration::from_millis(250));
            let _ = reader.get_mut().write_all(b"*-1\r\n");
        });
        let queue = RedisStreamsQueue::new(
            client(port, Duration::from_millis(220)),
            "tasks".into(),
            "workers".into(),
            Duration::from_millis(220),
        )
        .unwrap();
        let started = Instant::now();
        assert!(queue.claim("lease", 1).is_err());
        assert!(started.elapsed() < Duration::from_millis(330));
        server.join().unwrap();
        assert!(
            decode_messages(Reply::Array(Some(vec![Reply::Array(Some(vec![
                Reply::Bulk(Some(b"1-0".to_vec())),
                Reply::Array(Some(vec![Reply::Bulk(Some(b"odd".to_vec()))]))
            ]))])))
            .is_err()
        );
        assert!(queue.claim("lease", 0).is_err());
        assert!(queue.reclaim("lease", Duration::ZERO, "0-0", 1).is_err());
    }
}
