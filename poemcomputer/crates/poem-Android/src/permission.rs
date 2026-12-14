//! 权限审批的 `agentState` 维护与手机回复解析。纯逻辑。
//!
//! 约定（对照 Happy `BasePermissionHandler.ts`）：
//! - 请求写入 `requests[id]`；写入前先从 `completedRequests` 移除同 id，
//!   否则 App 认为已完成而不渲染审批卡片。
//! - 审批超时、找不到 pending 一律按拒绝/静默处理，**不得默认放行**。

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use tokio::sync::oneshot;

/// 最终决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approved,
    ApprovedForSession,
    Denied,
    Abort,
}

impl Decision {
    pub fn is_allow(self) -> bool {
        matches!(self, Self::Approved | Self::ApprovedForSession)
    }
}

/// 解析手机 `permission` RPC 的参数：`{id, approved, decision?}`。
pub fn parse_reply(params: &Value) -> Option<(String, Decision)> {
    let id = params.get("id")?.as_str()?.to_string();
    let approved = params.get("approved")?.as_bool()?;
    let decision = match (approved, params.get("decision").and_then(Value::as_str)) {
        (true, Some("approved_for_session")) => Decision::ApprovedForSession,
        (true, _) => Decision::Approved,
        (false, Some("abort")) => Decision::Abort,
        (false, _) => Decision::Denied,
    };
    Some((id, decision))
}

fn decision_str(d: Decision) -> &'static str {
    match d {
        Decision::Approved => "approved",
        Decision::ApprovedForSession => "approved_for_session",
        Decision::Denied => "denied",
        Decision::Abort => "abort",
    }
}

/// `agentState` 的权限部分：`requests` 与 `completedRequests`。
#[derive(Debug, Default, Clone)]
pub struct AgentState {
    requests: Map<String, Value>,
    completed: Map<String, Value>,
}

impl AgentState {
    /// 新增审批请求。
    pub fn add_request(&mut self, id: &str, tool: &str, args: Value, now_ms: u64) {
        self.completed.remove(id);
        self.requests.insert(
            id.into(),
            json!({"tool": tool, "arguments": args, "createdAt": now_ms}),
        );
    }

    /// 完成一个请求：从 `requests` 移到 `completedRequests`。返回是否存在。
    pub fn complete(&mut self, id: &str, d: Decision, now_ms: u64) -> bool {
        let Some(Value::Object(mut req)) = self.requests.remove(id) else {
            return false;
        };
        req.insert(
            "status".into(),
            json!(if d.is_allow() { "approved" } else { "denied" }),
        );
        req.insert("decision".into(), json!(decision_str(d)));
        req.insert("completedAt".into(), json!(now_ms));
        self.completed.insert(id.into(), Value::Object(req));
        true
    }

    /// 全部取消（用户 abort）。返回被取消的 id。
    pub fn cancel_all(&mut self, reason: &str, now_ms: u64) -> Vec<String> {
        let ids: Vec<String> = self.requests.keys().cloned().collect();
        for id in &ids {
            if let Some(Value::Object(mut req)) = self.requests.remove(id) {
                req.insert("status".into(), json!("canceled"));
                req.insert("reason".into(), json!(reason));
                req.insert("decision".into(), json!("abort"));
                req.insert("completedAt".into(), json!(now_ms));
                self.completed.insert(id.clone(), Value::Object(req));
            }
        }
        ids
    }

    pub fn pending_count(&self) -> usize {
        self.requests.len()
    }

    /// 序列化为待加密上传的 `agentState`。
    pub fn to_json(&self) -> Value {
        json!({"requests": self.requests, "completedRequests": self.completed})
    }
}

/// 等待手机回复的 pending 表。
#[derive(Default)]
pub struct Pending {
    waiters: HashMap<String, oneshot::Sender<Decision>>,
}

impl Pending {
    pub fn register(&mut self, id: &str) -> oneshot::Receiver<Decision> {
        let (tx, rx) = oneshot::channel();
        self.waiters.insert(id.into(), tx);
        rx
    }

    /// 回复到达。找不到 pending（可能已处理）返回 false，调用方静默忽略。
    pub fn resolve(&mut self, id: &str, d: Decision) -> bool {
        self.waiters.remove(id).is_some_and(|tx| tx.send(d).is_ok())
    }

    /// 全部以 abort 放行（对应 RPC `abort`）。
    pub fn abort_all(&mut self) -> usize {
        let n = self.waiters.len();
        for (_, tx) in self.waiters.drain() {
            let _ = tx.send(Decision::Abort);
        }
        n
    }

    /// 放弃等待（超时）：移除 waiter。调用方应把超时按拒绝处理。
    pub fn forget(&mut self, id: &str) {
        self.waiters.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_replies() {
        assert_eq!(
            parse_reply(&json!({"id":"a","approved":true})),
            Some(("a".into(), Decision::Approved))
        );
        assert_eq!(
            parse_reply(&json!({"id":"a","approved":true,"decision":"approved_for_session"})),
            Some(("a".into(), Decision::ApprovedForSession))
        );
        assert_eq!(
            parse_reply(&json!({"id":"a","approved":false})),
            Some(("a".into(), Decision::Denied))
        );
        assert_eq!(
            parse_reply(&json!({"id":"a","approved":false,"decision":"abort"})),
            Some(("a".into(), Decision::Abort))
        );
        // 缺字段一律不解析（不得当作放行）。
        assert_eq!(parse_reply(&json!({"id":"a"})), None);
        assert_eq!(parse_reply(&json!({"approved":true})), None);
        // approved=false 时 decision 即使写成 approved 也不得放行。
        assert!(
            !parse_reply(&json!({"id":"a","approved":false,"decision":"approved"}))
                .unwrap()
                .1
                .is_allow()
        );
    }

    #[test]
    fn re_request_clears_completed_entry() {
        let mut s = AgentState::default();
        s.add_request("t1", "Bash", json!({"command":"ls"}), 1);
        assert!(s.complete("t1", Decision::Approved, 2));
        assert!(s.to_json()["completedRequests"].get("t1").is_some());
        s.add_request("t1", "Bash", json!({}), 3);
        let j = s.to_json();
        assert!(j["completedRequests"].get("t1").is_none());
        assert!(j["requests"].get("t1").is_some());
    }

    #[test]
    fn complete_unknown_is_noop() {
        let mut s = AgentState::default();
        assert!(!s.complete("nope", Decision::Approved, 1));
    }

    #[test]
    fn cancel_all_marks_canceled() {
        let mut s = AgentState::default();
        s.add_request("a", "Bash", json!({}), 1);
        s.add_request("b", "Edit", json!({}), 1);
        let mut ids = s.cancel_all("Aborted by user", 9);
        ids.sort();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(s.pending_count(), 0);
        let j = s.to_json();
        assert_eq!(j["completedRequests"]["a"]["status"], "canceled");
        assert_eq!(j["completedRequests"]["a"]["reason"], "Aborted by user");
    }

    #[tokio::test]
    async fn pending_resolve_and_abort_all() {
        let mut p = Pending::default();
        let rx = p.register("a");
        assert!(p.resolve("a", Decision::Approved));
        assert_eq!(rx.await.unwrap(), Decision::Approved);
        assert!(!p.resolve("a", Decision::Approved)); // 只消费一次

        let r1 = p.register("x");
        let r2 = p.register("y");
        assert_eq!(p.abort_all(), 2);
        assert_eq!(r1.await.unwrap(), Decision::Abort);
        assert_eq!(r2.await.unwrap(), Decision::Abort);
    }
}
