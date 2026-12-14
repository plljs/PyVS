//! Scoped scheduler metadata. All transitions check the consumer group owner;
//! failure atomically acknowledges the old delivery and schedules a new one.
use super::*;
use serde_json::Value;

const TTL: &str = "604800";
const CANCEL_REQUEST: &str = r#"
local function check(k,t) local v=redis.call('TYPE',k).ok; if v~='none' and v~=t then error('invalid scheduler key type') end end
check(KEYS[1],'stream'); check(KEYS[2],'hash'); check(KEYS[3],'hash'); check(KEYS[4],'zset')
local raw=redis.call('HGET',KEYS[2],ARGV[1]); if not raw then return 0 end
local meta=cjson.decode(raw); if meta.stream_key~=KEYS[1] then return 0 end
if meta.status=='completed' or meta.status=='cancelled' then return 1 end
local id=meta.redis_message_id; if not id then error('missing delivery id') end
redis.call('XACK',KEYS[1],ARGV[2],id); redis.call('XDEL',KEYS[1],id); redis.call('ZREM',KEYS[4],ARGV[1])
meta.status='cancelled'; meta.cancelled_at=tonumber(redis.call('TIME')[1]); meta.error=nil; meta.retry_at=nil
redis.call('HSET',KEYS[2],ARGV[1],cjson.encode(meta)); redis.call('EXPIRE',KEYS[2],ARGV[3]); return 1
"#;
pub(super) struct TrackingKeys {
    meta: String,
    payload: String,
    retries: String,
    business: String,
}

const SUBMIT: &str = r#"
local function check(k,t) local v=redis.call('TYPE',k).ok; if v~='none' and v~=t then error('invalid scheduler key type') end end
check(KEYS[1],'stream'); check(KEYS[2],'hash'); check(KEYS[3],'hash'); check(KEYS[4],'set')
local fields=cjson.decode(ARGV[2]); if type(fields)~='table' or #fields==0 or #fields>1000 or #fields%2~=0 then error('invalid payload') end
for _,field in ipairs(fields) do if type(field)~='string' then error('invalid payload') end end
local old=redis.call('HGET',KEYS[2],ARGV[1]); if old then
 local meta=cjson.decode(old); if redis.call('HGET',KEYS[3],ARGV[1])~=ARGV[2] or meta.stream_key~=KEYS[1] then error('task ID already has different payload') end
 return meta.redis_message_id
end
local now=tonumber(redis.call('TIME')[1]); local meta=cjson.decode(ARGV[3]); meta.status='waiting'; meta.submitted_at=now; meta.retry_count=0; meta.stream_key=KEYS[1]
local id=redis.call('XADD',KEYS[1],'*',unpack(fields)); meta.redis_message_id=id
redis.call('HSET',KEYS[2],ARGV[1],cjson.encode(meta)); redis.call('HSET',KEYS[3],ARGV[1],ARGV[2]); redis.call('EXPIRE',KEYS[2],ARGV[4]); redis.call('EXPIRE',KEYS[3],ARGV[4])
if ARGV[5]=='1' then redis.call('SADD',KEYS[4],ARGV[1]); redis.call('EXPIRE',KEYS[4],ARGV[4]) end
return id
"#;

// KEYS: stream, metadata, payload, retry ZSET. ARGV: group, owner,
// stream id, transition, error, base delay, TTL. Read and validate before writes.
const TRANSITION: &str = r#"
local function check(k,t) local v=redis.call('TYPE',k).ok; if v~='none' and v~=t then error('invalid scheduler key type') end end
check(KEYS[1],'stream'); check(KEYS[2],'hash'); check(KEYS[3],'hash'); check(KEYS[4],'zset')
local p=redis.call('XPENDING',KEYS[1],ARGV[1],ARGV[3],ARGV[3],1); if #p==0 or p[1][2]~=ARGV[2] then return 0 end
local rows=redis.call('XRANGE',KEYS[1],ARGV[3],ARGV[3]); if #rows~=1 then return 0 end
local id=nil; local fields=rows[1][2]; for i=1,#fields,2 do if fields[i]=='item_id' then id=fields[i+1] end end
if not id then error('missing task ID') end
if ARGV[8]~='' and id~=ARGV[8] then return 0 end
local raw=redis.call('HGET',KEYS[2],id); local meta
if raw then meta=cjson.decode(raw) else meta={retry_count=0} end
if meta.stream_key and (meta.stream_key~=KEYS[1] or meta.redis_message_id~=ARGV[3]) then return 0 end
local previous=tonumber(meta.retry_count or 0); if not previous or previous<0 or previous%1~=0 then error('invalid retry count') end
local now=tonumber(redis.call('TIME')[1]); meta.stream_key=KEYS[1]; meta.redis_message_id=ARGV[3]
if ARGV[4]=='started' then
 meta.status='in_progress'; meta.started_at=now; meta.error=nil; meta.failed_at=nil; meta.retry_at=nil; meta.completed_at=nil
elseif ARGV[4]=='completed' then
 meta.status='completed'; meta.completed_at=now; meta.error=nil; meta.retry_at=nil
 redis.call('XACK',KEYS[1],ARGV[1],ARGV[3])
elseif ARGV[4]=='cancelled' then
 meta.status='cancelled'; meta.cancelled_at=now; meta.error=nil; meta.retry_at=nil
 redis.call('ZREM',KEYS[4],id); redis.call('XACK',KEYS[1],ARGV[1],ARGV[3])
elseif ARGV[4]=='failed' then
 local delay=tonumber(ARGV[6]); if not delay or delay<0 then error('invalid retry delay') end
 local payload=redis.call('HGET',KEYS[3],id); if not payload then payload=cjson.encode(fields) else
  local decoded=cjson.decode(payload); if type(decoded)~='table' or #decoded==0 or #decoded>1000 or #decoded%2~=0 then error('invalid retry payload') end
  for _,field in ipairs(decoded) do if type(field)~='string' then error('invalid retry payload') end end
 end
 meta.status='failed'; meta.error=ARGV[5]; meta.failed_at=now; meta.retry_count=previous+1; meta.retry_at=now+math.min(86400,delay*2^math.min(previous,20))
 redis.call('HSET',KEYS[3],id,payload); redis.call('EXPIRE',KEYS[3],ARGV[7]); redis.call('ZADD',KEYS[4],meta.retry_at,id); redis.call('EXPIRE',KEYS[4],ARGV[7]); redis.call('XACK',KEYS[1],ARGV[1],ARGV[3])
else error('invalid transition') end
redis.call('HSET',KEYS[2],id,cjson.encode(meta)); redis.call('EXPIRE',KEYS[2],ARGV[7]); return 1
"#;

const PROMOTE: &str = r#"
local function check(k,t) local v=redis.call('TYPE',k).ok; if v~='none' and v~=t then error('invalid scheduler key type') end end
check(KEYS[1],'stream'); check(KEYS[2],'hash'); check(KEYS[3],'hash'); check(KEYS[4],'zset')
local now=tonumber(redis.call('TIME')[1]); local ids=redis.call('ZRANGEBYSCORE',KEYS[4],'-inf',now,'LIMIT',0,ARGV[1]); local tasks={}
for _,id in ipairs(ids) do
 local raw=redis.call('HGET',KEYS[2],id); local payload=redis.call('HGET',KEYS[3],id)
 if not raw or not payload then error('missing retry state') end
 local meta=cjson.decode(raw); local fields=cjson.decode(payload)
 if type(meta)~='table' or type(fields)~='table' or meta.stream_key~=KEYS[1] or meta.status~='failed' or #fields==0 or #fields>1000 or #fields%2~=0 then error('invalid retry state') end
 for _,field in ipairs(fields) do if type(field)~='string' then error('invalid retry payload') end end
 table.insert(tasks,{id=id,meta=meta,fields=fields})
end
for _,task in ipairs(tasks) do
 local stream_id=redis.call('XADD',KEYS[1],'*',unpack(task.fields)); task.meta.redis_message_id=stream_id; task.meta.status='waiting'
 redis.call('HSET',KEYS[2],task.id,cjson.encode(task.meta)); redis.call('ZREM',KEYS[4],task.id)
end
if #tasks>0 then redis.call('EXPIRE',KEYS[2],ARGV[2]); redis.call('EXPIRE',KEYS[3],ARGV[2]); redis.call('EXPIRE',KEYS[4],ARGV[2]) end
return #tasks
"#;

const BUSINESS: &str = r#"
if redis.call('SCARD',KEYS[1])>1000 then error('business task exceeds item limit') end
local ids=redis.call('SMEMBERS',KEYS[1]); local result={}; for _,id in ipairs(ids) do local raw=redis.call('HGET',KEYS[2],id); table.insert(result,id); table.insert(result,raw or false) end; return result
"#;
const ALL_SCOPED: &str = "if redis.call('HLEN',KEYS[1])>1000 then error('task status listing exceeds item limit') end; return redis.call('HGETALL',KEYS[1])";

fn encoded(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl RedisStreamsQueue {
    /// Namespace must already identify workspace, user, and cube. Metadata is
    /// shared by labels while delayed retries remain per stream.
    pub fn with_task_tracking(mut self, namespace: &str) -> Result<Self, String> {
        identifier(namespace)?;
        self.tracking = Some(TrackingKeys {
            meta: format!("{namespace}:task_meta"),
            payload: format!("{namespace}:task_payload"),
            retries: format!("{}:retries", self.stream),
            business: format!("{namespace}:task_items:"),
        });
        Ok(self)
    }
    fn tracked_eval(
        &self,
        script: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<Reply, String> {
        let keys = self
            .tracking
            .as_ref()
            .ok_or("Redis task tracking is disabled")?;
        let mut parts = vec![
            b"EVAL".as_slice(),
            script.as_bytes(),
            b"4",
            self.stream.as_bytes(),
            keys.meta.as_bytes(),
            keys.payload.as_bytes(),
            keys.retries.as_bytes(),
        ];
        parts.extend(args.iter().map(|s| s.as_bytes()));
        self.execute(&parts, deadline)
    }
    pub(super) fn enqueue_tracked(
        &self,
        fields: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        if fields.is_empty() || fields.len() > 500 || fields.keys().any(|k| k.is_empty()) {
            return Err("invalid Redis stream fields".into());
        }
        let item = fields.get("item_id").ok_or("missing task ID")?;
        identifier(item)?;
        let business = fields.get("task_id").filter(|s| !s.is_empty());
        let keys = self
            .tracking
            .as_ref()
            .ok_or("Redis task tracking is disabled")?;
        let business_key = format!(
            "{}{}",
            keys.business,
            encoded(business.map_or("", String::as_str))
        );
        let flat: Vec<&str> = fields
            .iter()
            .flat_map(|(k, v)| [k.as_str(), v.as_str()])
            .collect();
        let payload = serde_json::to_string(&flat).map_err(|e| e.to_string())?;
        let metadata = serde_json::json!({"task_type":fields.get("label"),"mem_cube_id":fields.get("cube_id"),"business_task_id":business});
        let metadata = metadata.to_string();
        let id = string(self.execute(
            &[
                b"EVAL",
                SUBMIT.as_bytes(),
                b"4",
                self.stream.as_bytes(),
                keys.meta.as_bytes(),
                keys.payload.as_bytes(),
                business_key.as_bytes(),
                item.as_bytes(),
                payload.as_bytes(),
                metadata.as_bytes(),
                TTL.as_bytes(),
                if business.is_some() { b"1" } else { b"0" },
            ],
            self.deadline()?,
        )?)?;
        stream_id(&id)?;
        Ok(id)
    }
    pub(super) fn promote_retries(&self, count: usize, deadline: Instant) -> Result<(), String> {
        if self.tracking.is_none() {
            return Ok(());
        }
        match self.tracked_eval(PROMOTE, &[&count.to_string(), TTL], deadline)? {
            Reply::Integer(n) if n >= 0 && n as usize <= count => Ok(()),
            _ => Err("Redis retry promotion failed".into()),
        }
    }
    pub(super) fn mark_started(
        &self,
        messages: Vec<StreamMessage>,
        consumer: &str,
        deadline: Instant,
    ) -> Result<Vec<StreamMessage>, String> {
        if self.tracking.is_none() {
            return Ok(messages);
        }
        let mut owned = vec![];
        for message in messages {
            if self.transition(&message.id, consumer, "started", "", 0, "", deadline)? {
                owned.push(message);
            }
        }
        Ok(owned)
    }
    fn transition(
        &self,
        id: &str,
        consumer: &str,
        state: &str,
        error: &str,
        delay: i64,
        expected_item: &str,
        deadline: Instant,
    ) -> Result<bool, String> {
        match self.tracked_eval(
            TRANSITION,
            &[
                &self.group,
                consumer,
                id,
                state,
                error,
                &delay.to_string(),
                TTL,
                expected_item,
            ],
            deadline,
        )? {
            Reply::Integer(0) => Ok(false),
            Reply::Integer(1) => Ok(true),
            _ => Err("Redis task transition failed".into()),
        }
    }
    pub(super) fn finish_tracked(
        &self,
        id: &str,
        consumer: &str,
        failure: Option<(&str, i64)>,
    ) -> Result<bool, String> {
        let (state, error, delay) = failure.map_or(("completed", "", 0), |(error, delay)| {
            ("failed", error, delay)
        });
        self.transition(id, consumer, state, error, delay, "", self.deadline()?)
    }
    pub fn fail(
        &self,
        id: &str,
        consumer: &str,
        error: &str,
        retry_delay_seconds: i64,
    ) -> Result<bool, String> {
        stream_id(id)?;
        identifier(consumer)?;
        if error.trim().is_empty() || error.len() > 65536 || retry_delay_seconds < 0 {
            return Err("invalid Redis failure metadata".into());
        }
        self.finish_tracked(id, consumer, Some((error, retry_delay_seconds)))
    }
    /// Bind the public task ID to the immutable stream record in the same
    /// ownership check, so a receipt cannot relabel another owned delivery.
    pub fn transition_task(
        &self,
        id: &str,
        consumer: &str,
        item: &str,
        failure: Option<(&str, i64)>,
    ) -> Result<bool, String> {
        stream_id(id)?;
        identifier(consumer)?;
        identifier(item)?;
        let (state, error, delay) = failure.map_or(("completed", "", 0), |(error, delay)| {
            ("failed", error, delay)
        });
        if delay < 0 || error.len() > 65536 || (failure.is_some() && error.trim().is_empty()) {
            return Err("invalid Redis failure metadata".into());
        }
        self.transition(id, consumer, state, error, delay, item, self.deadline()?)
    }
    pub fn request_cancellation(&self, item: &str) -> Result<bool, String> {
        identifier(item)?;
        let deadline = self.deadline()?;
        self.ensure_group(deadline)?;
        match self.tracked_eval(CANCEL_REQUEST, &[item, &self.group, TTL], deadline)? {
            Reply::Integer(0) => Ok(false),
            Reply::Integer(1) => Ok(true),
            _ => Err("invalid cancellation reply".into()),
        }
    }
    pub fn cancel_task(&self, id: &str, consumer: &str, item: &str) -> Result<bool, String> {
        stream_id(id)?;
        identifier(consumer)?;
        identifier(item)?;
        self.transition(id, consumer, "cancelled", "", 0, item, self.deadline()?)
    }
    pub fn task_fields(&self, id: &str) -> Result<Option<BTreeMap<String, String>>, String> {
        identifier(id)?;
        let keys = self
            .tracking
            .as_ref()
            .ok_or("Redis task tracking is disabled")?;
        let reply = self.execute(
            &[b"HGET", keys.payload.as_bytes(), id.as_bytes()],
            self.deadline()?,
        )?;
        if matches!(reply, Reply::Bulk(None)) {
            return Ok(None);
        }
        let raw = string(reply)?;
        let fields: Vec<String> =
            serde_json::from_str(&raw).map_err(|_| "invalid cancellation payload")?;
        if fields.is_empty() || fields.len() > 1000 || fields.len() % 2 != 0 {
            return Err("invalid cancellation fields".into());
        }
        let mut result = BTreeMap::new();
        for pair in fields.chunks_exact(2) {
            if pair[0].is_empty() || result.insert(pair[0].clone(), pair[1].clone()).is_some() {
                return Err("duplicate cancellation field".into());
            }
        }
        Ok(Some(result))
    }
    pub fn task_statuses(&self, ids: &[String]) -> Result<Vec<Option<Value>>, String> {
        batch(ids.len())?;
        for id in ids {
            identifier(id)?;
        }
        let keys = self
            .tracking
            .as_ref()
            .ok_or("Redis task tracking is disabled")?;
        let mut parts = vec![b"HMGET".as_slice(), keys.meta.as_bytes()];
        parts.extend(ids.iter().map(|s| s.as_bytes()));
        let values = array(self.execute(&parts, self.deadline()?)?)?;
        if values.len() != ids.len() {
            return Err("invalid Redis status batch".into());
        }
        values.into_iter().map(parse_status).collect()
    }
    /// Bounded equivalent of upstream's per-user listing. The namespace also
    /// includes workspace and cube; callers cannot enumerate other tenants.
    pub fn all_task_statuses(&self) -> Result<BTreeMap<String, Value>, String> {
        let keys = self
            .tracking
            .as_ref()
            .ok_or("Redis task tracking is disabled")?;
        let values = array(self.execute(
            &[b"EVAL", ALL_SCOPED.as_bytes(), b"1", keys.meta.as_bytes()],
            self.deadline()?,
        )?)?;
        if values.len() > 2000 || values.len() % 2 != 0 {
            return Err("invalid Redis task listing".into());
        }
        let mut values = values.into_iter();
        let mut tasks = BTreeMap::new();
        while let Some(id) = values.next() {
            let id = string(id)?;
            identifier(&id)?;
            let status = parse_status(values.next().ok_or("missing Redis task status")?)?
                .ok_or("missing Redis task status")?;
            if tasks.insert(id, status).is_some() {
                return Err("duplicate Redis task status".into());
            }
        }
        Ok(tasks)
    }
    /// Upstream business-task aggregation, restricted to this caller's scope.
    pub fn business_task_status(&self, id: &str) -> Result<Option<Value>, String> {
        identifier(id)?;
        let keys = self
            .tracking
            .as_ref()
            .ok_or("Redis task tracking is disabled")?;
        let key = format!("{}{}", keys.business, encoded(id));
        let values = array(self.execute(
            &[
                b"EVAL",
                BUSINESS.as_bytes(),
                b"2",
                key.as_bytes(),
                keys.meta.as_bytes(),
            ],
            self.deadline()?,
        )?)?;
        if values.is_empty() {
            return Ok(None);
        }
        if values.len() % 2 != 0 || values.len() > 2000 {
            return Err("invalid business task state".into());
        }
        let item_count = values.len() / 2;
        let mut statuses = vec![];
        let mut errors = vec![];
        let mut failed = false;
        let mut complete = true;
        let mut values = values.into_iter();
        while let Some(item) = values.next() {
            let _item = string(item)?;
            let raw = parse_status(values.next().ok_or("missing business status")?)?;
            let Some(raw) = raw else {
                continue;
            };
            let status = raw["status"]
                .as_str()
                .ok_or("invalid business item status")?;
            failed |= status == "failed";
            complete &= status == "completed";
            if status == "failed" {
                if let Some(error) = raw["error"].as_str() {
                    errors.push(error.to_owned());
                }
            }
            statuses.push(status.to_owned());
        }
        if statuses.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            serde_json::json!({"business_task_id":id,"item_count":item_count,"status":if failed{"failed"}else if complete{"completed"}else if statuses.iter().all(|s| matches!(s.as_str(), "completed" | "cancelled")){"cancelled"}else{"in_progress"},"item_statuses":statuses,"errors":errors}),
        ))
    }
}
fn parse_status(reply: Reply) -> Result<Option<Value>, String> {
    if matches!(reply, Reply::Bulk(None)) {
        return Ok(None);
    }
    let value: Value =
        serde_json::from_str(&string(reply)?).map_err(|_| "malformed Redis task status")?;
    if !value.is_object()
        || !matches!(
            value["status"].as_str(),
            Some("waiting" | "in_progress" | "completed" | "failed" | "cancelled")
        )
    {
        return Err("invalid Redis task status".into());
    }
    if value
        .get("retry_count")
        .is_some_and(|v| v.as_u64().is_none())
        || value
            .get("error")
            .is_some_and(|v| !v.is_null() && !v.is_string())
    {
        return Err("invalid Redis task retry metadata".into());
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos_redis_resp;
    use std::io::{BufReader, Write};
    fn bulk(s: &str) -> Vec<u8> {
        format!("${}\r\n{}\r\n", s.len(), s).into_bytes()
    }
    #[test]
    fn tracker_protocol_persists_scoped_failure_retry_and_business_aggregate() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let status = r#"{"status":"failed","error":"provider down","retry_count":2,"retry_at":1800000000}"#;
            let replies = vec![
                bulk("10-0"),
                b":0\r\n".to_vec(),
                b":1\r\n".to_vec(),
                [b"*2\r\n".to_vec(), bulk(status), b"$-1\r\n".to_vec()].concat(),
                [
                    b"*4\r\n".to_vec(),
                    bulk("job"),
                    bulk(status),
                    bulk("job-two"),
                    bulk(r#"{"status":"completed"}"#),
                ]
                .concat(),
                [b"*2\r\n".to_vec(), bulk("job"), bulk(status)].concat(),
            ];
            let mut commands = vec![];
            for reply in replies {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                let command = array(memos_redis_resp::read_reply(&mut reader).unwrap())
                    .unwrap()
                    .into_iter()
                    .map(|v| string(v).unwrap())
                    .collect::<Vec<_>>();
                commands.push(command);
                reader.get_mut().write_all(&reply).unwrap();
            }
            commands
        });
        let client = Arc::new(
            RedisGcraClient::new(
                "127.0.0.1".into(),
                port,
                0,
                None,
                None,
                Duration::from_secs(2),
                false,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
            )
            .unwrap(),
        );
        let queue = RedisStreamsQueue::new(
            client,
            "scope:query".into(),
            "workers".into(),
            Duration::from_secs(2),
        )
        .unwrap()
        .with_task_tracking("scope")
        .unwrap();
        let fields = BTreeMap::from([
            ("item_id".into(), "job".into()),
            ("task_id".into(), "business:one".into()),
            ("cube_id".into(), "cube".into()),
            ("label".into(), "query".into()),
        ]);
        assert_eq!(queue.enqueue(&fields).unwrap(), "10-0");
        assert!(!queue.fail("10-0", "stale", "provider down", 3).unwrap());
        assert!(queue.fail("10-0", "owner", "provider down", 3).unwrap());
        let statuses = queue
            .task_statuses(&["job".into(), "absent".into()])
            .unwrap();
        assert_eq!(statuses[0].as_ref().unwrap()["retry_count"], 2);
        assert!(statuses[1].is_none());
        let aggregate = queue.business_task_status("business:one").unwrap().unwrap();
        assert_eq!(aggregate["status"], "failed");
        assert_eq!(aggregate["item_count"], 2);
        assert_eq!(aggregate["errors"], serde_json::json!(["provider down"]));
        let all = queue.all_task_statuses().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all["job"]["retry_count"], 2);
        assert!(queue.fail("10-0", "owner", "", 0).is_err());
        assert!(queue.fail("10-0", "owner", "error", -1).is_err());
        let commands = server.join().unwrap();
        assert_eq!(
            &commands[0][3..7],
            &[
                "scope:query",
                "scope:task_meta",
                "scope:task_payload",
                "scope:task_items:627573696e6573733a6f6e65"
            ]
        );
        assert_eq!(commands[0][10], TTL);
        let meta: Value = serde_json::from_str(&commands[0][9]).unwrap();
        assert_eq!(meta["mem_cube_id"], "cube");
        assert_eq!(meta["business_task_id"], "business:one");
        for (index, owner) in [(1, "stale"), (2, "owner")] {
            assert_eq!(commands[index][8], owner);
            assert_eq!(commands[index][10], "failed");
            assert_eq!(commands[index][12], "3");
            assert!(commands[index][1].contains("p[1][2]~=ARGV[2]"));
            assert!(commands[index][1].contains("delay*2^math.min(previous,20)"));
            assert!(commands[index][1].contains("redis.call('XACK'"));
        }
        assert_eq!(&commands[3], &["HMGET", "scope:task_meta", "job", "absent"]);
        assert!(commands[5][1].contains("HLEN"));
        assert_eq!(commands[5][3], "scope:task_meta");
    }
    #[test]
    fn malformed_status_and_unknown_state_are_rejected() {
        assert!(parse_status(Reply::Bulk(Some(b"[]".to_vec()))).is_err());
        assert!(parse_status(Reply::Bulk(Some(br#"{"status":"done"}"#.to_vec()))).is_err());
        assert!(parse_status(Reply::Bulk(Some(b"not-json".to_vec()))).is_err());
        assert!(parse_status(Reply::Bulk(None)).unwrap().is_none());
    }
}
