//! PoemAI 查询事件系统模块。
//!
//! 本模块提供事件发射器 trait 和基本实现，用于查询循环中的事件分发。
//! 与 poem_protocol::QueryEvent 配合，为 core 层提供统一的事件回调接口。
//!
//! 文件名称：events.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_protocol::QueryEvent;

/// 事件接收器 trait。
///
/// 实现该 trait 可以接收查询循环中产生的所有协议事件。
/// 典型实现包括：UI 事件队列、日志记录器、测试桩。
pub trait EventSink: Send {
    /// 发射一个查询事件。
    ///
    /// # 参数
    /// - `self`: 事件接收器对象
    /// - `event`: 待发射的协议事件
    ///
    /// # 返回值
    /// 返回布尔值表示发射是否成功
    ///
    /// # 功能说明
    /// 实现方应保证该方法不会阻塞过久；如需异步处理，可在内部缓冲。
    fn emit(&mut self, event: QueryEvent) -> bool;

    /// 刷新缓冲事件。
    ///
    /// # 参数
    /// - `self`: 事件接收器对象
    ///
    /// # 功能说明
    /// 默认实现为空操作。实现方可以在需要确保所有事件已送达时覆盖此方法。
    fn flush(&mut self) {}

    /// 返回已发射事件数量。
    ///
    /// # 参数
    /// - `self`: 事件接收器对象
    ///
    /// # 返回值
    /// 返回已发射事件数量，默认返回0
    ///
    /// # 功能说明
    /// 默认返回 0；实现方可覆盖以提供精确计数。
    fn emitted_count(&self) -> usize {
        0
    }
}

/// 内存事件收集器结构体。
///
/// 将所有接收到的事件存储在内存中，供测试和诊断使用。
#[derive(Debug, Clone, Default)]
pub struct VecEventSink {
    /// 已收集的事件列表。
    events: Vec<QueryEvent>,
}

impl VecEventSink {
    /// 创建空的事件收集器。
    ///
    /// # 返回值
    /// 返回空的VecEventSink实例
    pub fn new() -> Self {
        Self { events: Vec::new() }
    }

    /// 返回已收集事件的引用。
    ///
    /// # 返回值
    /// 返回事件列表的切片引用
    pub fn events(&self) -> &[QueryEvent] {
        &self.events
    }

    /// 消费收集器并返回事件列表。
    ///
    /// # 返回值
    /// 返回收集的所有事件
    pub fn into_events(self) -> Vec<QueryEvent> {
        self.events
    }

    /// 清空已收集的事件。
    ///
    /// # 参数
    /// - `self`: 事件收集器对象
    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// 返回事件数量。
    ///
    /// # 返回值
    /// 返回已收集事件的数量
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// 判断是否为空。
    ///
    /// # 返回值
    /// 如果没有事件返回true，否则返回false
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// 按类型过滤事件。
    ///
    /// # 参数
    /// - `self`: 事件收集器对象
    /// - `event_type`: 事件类型名称
    ///
    /// # 返回值
    /// 返回匹配类型的事件引用列表
    pub fn filter_by_type(&self, event_type: &str) -> Vec<&QueryEvent> {
        // 遍历所有事件，过滤出匹配类型的事件
        self.events
            .iter()
            .filter(|e| e.event_type() == event_type)
            .collect()
    }

    /// 返回所有 AssistantDelta 事件的文本拼接。
    ///
    /// # 返回值
    /// 返回助手文本的拼接字符串
    pub fn assistant_text(&self) -> String {
        // 遍历事件，提取助手增量文本
        self.events
            .iter()
            .filter_map(|e| match e {
                QueryEvent::AssistantDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

impl EventSink for VecEventSink {
    /// 发射事件。
    fn emit(&mut self, event: QueryEvent) -> bool {
        self.events.push(event);
        true
    }

    /// 返回已发射事件数量。
    fn emitted_count(&self) -> usize {
        self.events.len()
    }
}

/// 空事件接收器。
///
/// 丢弃所有事件，用于不需要事件处理的场景。
#[derive(Debug, Clone, Default)]
pub struct NullEventSink;

impl NullEventSink {
    /// 创建空事件接收器。
    pub fn new() -> Self {
        Self
    }
}

impl EventSink for NullEventSink {
    fn emit(&mut self, _event: QueryEvent) -> bool {
        true
    }
}

/// 多播事件接收器。
///
/// 将事件分发到多个接收器，任一接收器返回 false 不影响其他接收器。
#[derive(Debug, Default)]
pub struct MultiEventSink {
    /// 是否有任一接收器返回 false。
    had_failure: bool,
}

impl MultiEventSink {
    /// 创建多播事件接收器。
    pub fn new() -> Self {
        Self { had_failure: false }
    }

    /// 返回是否有接收失败。
    pub fn had_failure(&self) -> bool {
        self.had_failure
    }

    /// 重置失败标记。
    pub fn reset_failure(&mut self) {
        self.had_failure = false;
    }

    /// 向多个接收器广播事件。
    ///
    /// `sinks` 是接收器切片；`event` 是待广播的事件。
    /// 所有接收器都会收到事件，即使某个接收器返回 false。
    pub fn broadcast(sinks: &mut [&mut dyn EventSink], event: &QueryEvent) -> bool {
        let mut all_ok = true;
        for sink in sinks.iter_mut() {
            if !sink.emit(event.clone()) {
                all_ok = false;
            }
        }
        all_ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::SessionId;

    #[test]
    fn vec_event_sink_collects_events() {
        let mut sink = VecEventSink::new();
        assert!(sink.is_empty());

        sink.emit(QueryEvent::AssistantDelta {
            text: "你好".to_string(),
        });
        sink.emit(QueryEvent::AssistantDelta {
            text: "世界".to_string(),
        });

        assert_eq!(sink.len(), 2);
        assert_eq!(sink.assistant_text(), "你好世界");
    }

    #[test]
    fn vec_event_sink_filter_by_type() {
        let mut sink = VecEventSink::new();
        sink.emit(QueryEvent::Started {
            session_id: SessionId::new("s1").unwrap(),
        });
        sink.emit(QueryEvent::AssistantDelta {
            text: "hello".to_string(),
        });
        sink.emit(QueryEvent::Finished {
            session_id: SessionId::new("s1").unwrap(),
        });

        let deltas = sink.filter_by_type("assistant_delta");
        assert_eq!(deltas.len(), 1);
    }

    #[test]
    fn null_event_sink_accepts_all() {
        let mut sink = NullEventSink::new();
        assert!(sink.emit(QueryEvent::Ping));
        assert_eq!(sink.emitted_count(), 0);
    }

    #[test]
    fn multi_event_sink_broadcast() {
        let mut sink1 = VecEventSink::new();
        let mut sink2 = VecEventSink::new();

        let event = QueryEvent::AssistantDelta {
            text: "test".to_string(),
        };
        let ok = MultiEventSink::broadcast(&mut [&mut sink1, &mut sink2], &event);
        assert!(ok);
        assert_eq!(sink1.len(), 1);
        assert_eq!(sink2.len(), 1);
    }

    #[test]
    fn vec_event_sink_into_events() {
        let mut sink = VecEventSink::new();
        sink.emit(QueryEvent::Ping);
        let events = sink.into_events();
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn vec_event_sink_clear() {
        let mut sink = VecEventSink::new();
        sink.emit(QueryEvent::Ping);
        assert!(!sink.is_empty());
        sink.clear();
        assert!(sink.is_empty());
    }

    #[test]
    fn vec_event_sink_emitted_count() {
        let mut sink = VecEventSink::new();
        assert_eq!(sink.emitted_count(), 0);
        sink.emit(QueryEvent::Ping);
        sink.emit(QueryEvent::Ping);
        assert_eq!(sink.emitted_count(), 2);
    }

    #[test]
    fn null_event_sink_discards_all() {
        let mut sink = NullEventSink::new();
        sink.emit(QueryEvent::AssistantDelta {
            text: "discarded".to_string(),
        });
        sink.emit(QueryEvent::Ping);
        assert_eq!(sink.emitted_count(), 0);
    }

    #[test]
    fn multi_event_sink_broadcast_failure_tracking() {
        let mut sink1 = VecEventSink::new();
        let mut failing = FailingEventSink;
        let event = QueryEvent::Ping;

        let ok = MultiEventSink::broadcast(&mut [&mut sink1, &mut failing], &event);
        assert!(!ok);
        assert_eq!(sink1.len(), 1);
    }

    /// 测试用失败接收器。
    struct FailingEventSink;

    impl EventSink for FailingEventSink {
        fn emit(&mut self, _event: QueryEvent) -> bool {
            false
        }
    }

    #[test]
    fn vec_event_sink_filter_multiple_types() {
        let mut sink = VecEventSink::new();
        sink.emit(QueryEvent::Started {
            session_id: SessionId::new("s1").unwrap(),
        });
        sink.emit(QueryEvent::AssistantDelta {
            text: "hello".to_string(),
        });
        sink.emit(QueryEvent::AssistantDelta {
            text: "world".to_string(),
        });
        sink.emit(QueryEvent::Finished {
            session_id: SessionId::new("s1").unwrap(),
        });

        assert_eq!(sink.filter_by_type("assistant_delta").len(), 2);
        assert_eq!(sink.filter_by_type("started").len(), 1);
        assert_eq!(sink.filter_by_type("finished").len(), 1);
        assert_eq!(sink.filter_by_type("ping").len(), 0);
    }
}
