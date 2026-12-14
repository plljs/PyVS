//! 接收游标。规则（历史上出过 bug）：
//! - 只因"实际收到并路由的消息"推进；**禁止**用自己 POST 响应里的 seq 推进。
//! - 收到 `seq != last+1` 时丢弃本条，改走 HTTP 补取。

/// 对一条 `new-message` 的处理结论。
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 连续，路由并推进。
    Accept,
    /// 重复或过期，忽略。
    Stale,
    /// 有缺口，需 `GET ...?after_seq=<cursor>` 补取。
    Gap { after_seq: u64 },
}

#[derive(Debug, Default)]
pub struct Cursor {
    last_received_seq: u64,
}

impl Cursor {
    pub fn new(last: u64) -> Self {
        Self {
            last_received_seq: last,
        }
    }

    pub fn last(&self) -> u64 {
        self.last_received_seq
    }

    /// 处理 socket 推送的一条消息。
    pub fn on_push(&mut self, seq: u64) -> Verdict {
        if seq <= self.last_received_seq {
            Verdict::Stale
        } else if seq == self.last_received_seq + 1 {
            self.last_received_seq = seq;
            Verdict::Accept
        } else {
            Verdict::Gap {
                after_seq: self.last_received_seq,
            }
        }
    }

    /// 处理补取到的一条（按 seq 升序喂入）；返回是否应路由。
    pub fn on_fetched(&mut self, seq: u64) -> bool {
        if seq == self.last_received_seq + 1 {
            self.last_received_seq = seq;
            true
        } else {
            false
        }
    }

    /// 补取路径：仅当 `seq` 比游标新才返回 true 并推进（避免与 socket 推送重复路由）。
    pub fn advance_if_newer(&mut self, seq: u64) -> bool {
        if seq > self.last_received_seq {
            self.last_received_seq = seq;
            true
        } else {
            false
        }
    }

    // 注意：故意不提供 "on_own_post_response(seq)"。自己 POST 的 seq 不得推进游标。
}

/// 补取分页是否应继续：`hasMore && maxSeq==afterSeq` 视为卡住，必须中止防死循环。
pub fn should_continue_fetch(has_more: bool, max_seq: u64, after_seq: u64) -> bool {
    has_more && max_seq != after_seq
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contiguous_advances() {
        let mut c = Cursor::new(0);
        assert_eq!(c.on_push(1), Verdict::Accept);
        assert_eq!(c.on_push(2), Verdict::Accept);
        assert_eq!(c.last(), 2);
    }

    #[test]
    fn duplicate_is_stale() {
        let mut c = Cursor::new(5);
        assert_eq!(c.on_push(5), Verdict::Stale);
        assert_eq!(c.on_push(3), Verdict::Stale);
        assert_eq!(c.last(), 5);
    }

    /// 乱序场景：自己启动事件的 POST 先拿到 seq 2，手机的第 1 条消息随后推送。
    /// 自己 POST 的响应不推进游标，因此手机消息 seq=1 仍被接受，不丢。
    #[test]
    fn own_post_does_not_skip_phone_message() {
        let mut c = Cursor::new(0);
        // 自己的 POST 返回 seq=2：没有任何接口可以用它推进游标。
        assert_eq!(c.last(), 0);
        assert_eq!(c.on_push(1), Verdict::Accept); // 手机消息
        assert_eq!(c.on_push(2), Verdict::Accept); // 自己的消息回流
    }

    #[test]
    fn gap_requests_fetch_and_fetch_fills() {
        let mut c = Cursor::new(1);
        assert_eq!(c.on_push(4), Verdict::Gap { after_seq: 1 });
        assert_eq!(c.last(), 1);
        assert!(c.on_fetched(2));
        assert!(c.on_fetched(3));
        assert!(c.on_fetched(4));
        assert!(!c.on_fetched(4));
        assert_eq!(c.last(), 4);
    }

    #[test]
    fn stuck_pagination_stops() {
        assert!(should_continue_fetch(true, 10, 5));
        assert!(!should_continue_fetch(true, 5, 5));
        assert!(!should_continue_fetch(false, 10, 5));
    }
}
