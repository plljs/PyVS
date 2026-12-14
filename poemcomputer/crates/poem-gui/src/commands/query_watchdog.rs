//! GUI 查询「无进展」看门狗的判定逻辑。
//!
//! 看门狗只回答两个问题：
//! 1. 现在允许多久没有任何事件？—— 正在执行的工具自己带有超时（Shell 命令、`TaskOutput`
//!    阻塞等待等），GUI 不能比工具本身更早判死，否则合法的长时间命令/等待会被误杀。
//! 2. 真正超时时，卡在哪里？—— 模型、MCP、命令行、子智能体、其他工具要分开报告，
//!    用户才能知道该检查什么。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 进程级单调时钟零点：父查询自己的事件和子智能体的心跳用同一个时间轴，才能直接比较。
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

pub(crate) fn now_ms() -> u64 {
    epoch().elapsed().as_millis() as u64
}

fn heartbeats() -> std::sync::MutexGuard<'static, HashMap<String, u64>> {
    static BEATS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    BEATS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 子智能体（或其他后台工作）产生了事件：刷新所属会话的进展心跳。
///
/// 前台的 `Agent`/`TaskOutput` 等待期间，父查询自己没有新事件，但子智能体仍在持续工作；
/// 只看父事件会把这种合法的长时间工作误判为「无进展」。
pub(crate) fn note_session_progress(session_id: &str) {
    heartbeats().insert(session_id.to_string(), now_ms());
}

/// 会话最近一次子智能体进展（`now_ms` 时间轴）；从未有过则为 0。
pub(crate) fn last_session_progress_ms(session_id: &str) -> u64 {
    heartbeats().get(session_id).copied().unwrap_or(0)
}

/// 工具自己的超时到期后，GUI 再多等的宽限时间：让工具先返回它自己的超时结果。
const TOOL_TIMEOUT_GRACE: Duration = Duration::from_secs(60);
/// `TaskOutput` 未指定 `timeout` 时的默认等待时长（与工具 schema 的默认值一致）。
const TASK_OUTPUT_DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const SHELL_DEFAULT_TIMEOUT_MS: u64 = 120_000;
const SHELL_MAX_TIMEOUT_MS: u64 = 600_000;
/// MCP 工具调用的超时，与 CLI 运行时（`POEM_MCP_TOOL_TIMEOUT_MS`，默认 300 秒）保持一致。
const MCP_TOOL_DEFAULT_TIMEOUT_MS: u64 = 300_000;

/// 无进展时，卡住的是哪一类操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StallKind {
    /// 没有任何工具在执行：模型/网络/服务端沉默。
    Model,
    Mcp,
    Shell,
    /// 等待或驱动子智能体（`TaskOutput`、`Agent` 等）。
    SubAgent,
    /// 其他工具。
    Tool,
}

impl StallKind {
    /// 对应的翻译 key，参数：`tool`、`seconds`、`waited`、`running`。
    pub(crate) fn message_key(self) -> &'static str {
        match self {
            Self::Model => "gui.queryStalled.model",
            Self::Mcp => "gui.queryStalled.mcp",
            Self::Shell => "gui.queryStalled.shell",
            Self::SubAgent => "gui.queryStalled.subagent",
            Self::Tool => "gui.queryStalled.tool",
        }
    }
}

pub(crate) fn classify_tool(name: &str) -> StallKind {
    if name.starts_with("mcp__") || name == "McpCall" {
        StallKind::Mcp
    } else if matches!(
        name.to_ascii_lowercase().as_str(),
        "shell" | "bash" | "powershell"
    ) {
        StallKind::Shell
    } else if matches!(name, "TaskOutput" | "Agent" | "Task" | "SendMessage") {
        StallKind::SubAgent
    } else {
        StallKind::Tool
    }
}

fn positive_env_ms(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
}

fn declared_timeout_ms(input_json: &str) -> Option<u64> {
    let value: serde_json::Value = serde_json::from_str(input_json).ok()?;
    ["timeout", "timeout_ms"].iter().find_map(|key| {
        let field = value.get(key)?;
        field
            .as_u64()
            .or_else(|| field.as_f64().filter(|n| *n > 0.0).map(|n| n as u64))
    })
}

/// 该工具调用允许的「无事件」时长；`None` 表示沿用 GUI 基础时限。
///
/// 只有工具自己带有明确超时语义的调用才会延长：Shell 命令按其 `timeout`
/// （上限为 `BASH_MAX_TIMEOUT_MS`），`TaskOutput` 按其 `timeout`，MCP 调用按
/// `POEM_MCP_TOOL_TIMEOUT_MS`（默认 300 秒）。子智能体的活动通过它们的事件刷新进展，不需要延长。
pub(crate) fn tool_allowance(name: &str, input_json: &str) -> Option<Duration> {
    let declared = declared_timeout_ms(input_json);
    match classify_tool(name) {
        StallKind::Shell => {
            let max = positive_env_ms("BASH_MAX_TIMEOUT_MS").unwrap_or(SHELL_MAX_TIMEOUT_MS);
            let default =
                positive_env_ms("BASH_DEFAULT_TIMEOUT_MS").unwrap_or(SHELL_DEFAULT_TIMEOUT_MS);
            let timeout = declared.map(|ms| ms.min(max)).unwrap_or(default);
            Some(Duration::from_millis(timeout) + TOOL_TIMEOUT_GRACE)
        }
        // MCP 工具调用自己的超时是 300 秒，比 GUI 的 180 秒基础时限长。不放宽的话，一个合法
        // 跑 3～5 分钟的 MCP 调用会被误判为「无进展」，用户看到的就是 MCP 报错。
        StallKind::Mcp => {
            let timeout =
                positive_env_ms("POEM_MCP_TOOL_TIMEOUT_MS").unwrap_or(MCP_TOOL_DEFAULT_TIMEOUT_MS);
            Some(Duration::from_millis(timeout) + TOOL_TIMEOUT_GRACE)
        }
        StallKind::SubAgent if name == "TaskOutput" => {
            let timeout = declared
                .map(Duration::from_millis)
                .unwrap_or(TASK_OUTPUT_DEFAULT_TIMEOUT);
            Some(timeout + TOOL_TIMEOUT_GRACE)
        }
        _ => None,
    }
}

/// 无进展计时器：把「事件到来则清零、权限审批期间暂停、其余累加」这套规则从轮询循环里
/// 抽出来，使它可以不依赖真实时钟和 Tauri 直接测试。
#[derive(Debug, Default)]
pub(crate) struct StallClock {
    silent: Duration,
    seen_event_ms: u64,
    waited_for_permission: Duration,
}

impl StallClock {
    /// 推进一个轮询间隔。`last_event_ms` 是最近一次事件的时间戳；`awaiting_permission`
    /// 为真时只累计审批等待时间、不累计静默时间。返回当前的静默时长。
    pub(crate) fn tick(
        &mut self,
        slice: Duration,
        last_event_ms: u64,
        awaiting_permission: bool,
    ) -> Duration {
        if awaiting_permission {
            self.waited_for_permission += slice;
            return self.silent;
        }
        if last_event_ms != self.seen_event_ms {
            self.seen_event_ms = last_event_ms;
            self.silent = Duration::ZERO;
        } else {
            self.silent += slice;
        }
        self.silent
    }

    pub(crate) fn waited_for_permission(&self) -> Duration {
        self.waited_for_permission
    }

    /// 是否已经超过允许的静默时长。
    pub(crate) fn is_stalled(&self, limit: Duration) -> bool {
        self.silent >= limit
    }
}

struct Entry {
    name: String,
    started_at: Instant,
    allowance: Option<Duration>,
}

/// 卡住的操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Culprit {
    pub name: String,
    pub kind: StallKind,
    pub running: Duration,
}

/// 当前正在执行的工具调用。
#[derive(Default)]
pub(crate) struct InFlightTools {
    inner: Mutex<BTreeMap<String, Entry>>,
}

impl InFlightTools {
    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn begin(&self, id: &str, name: &str, input_json: &str) {
        self.entries().insert(
            id.to_string(),
            Entry {
                name: name.to_string(),
                started_at: Instant::now(),
                allowance: tool_allowance(name, input_json),
            },
        );
    }

    pub(crate) fn finish(&self, id: &str) {
        self.entries().remove(id);
    }

    /// 当前允许的最长无事件时长：基础时限与所有在途工具的允许时长取最大。
    pub(crate) fn limit(&self, base: Duration) -> Duration {
        self.entries()
            .values()
            .filter_map(|entry| entry.allowance)
            .fold(base, Duration::max)
    }

    /// 最值得怀疑的操作：在途工具里运行最久的一个；没有在途工具则是模型。
    pub(crate) fn culprit(&self) -> Option<Culprit> {
        self.entries()
            .values()
            .max_by_key(|entry| entry.started_at.elapsed())
            .map(|entry| Culprit {
                name: entry.name.clone(),
                kind: classify_tool(&entry.name),
                running: entry.started_at.elapsed(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_heartbeat_is_per_session_and_monotonic() {
        let a = "heartbeat-test-a";
        assert_eq!(last_session_progress_ms(a), 0);
        note_session_progress(a);
        let first = last_session_progress_ms(a);
        std::thread::sleep(Duration::from_millis(5));
        note_session_progress(a);
        assert!(last_session_progress_ms(a) > first);
        assert_eq!(last_session_progress_ms("heartbeat-test-b"), 0);
    }

    #[test]
    fn classifies_tools_by_what_can_actually_stall() {
        assert_eq!(classify_tool("mcp__cad__open"), StallKind::Mcp);
        assert_eq!(classify_tool("McpCall"), StallKind::Mcp);
        assert_eq!(classify_tool("Shell"), StallKind::Shell);
        assert_eq!(classify_tool("PowerShell"), StallKind::Shell);
        assert_eq!(classify_tool("bash"), StallKind::Shell);
        assert_eq!(classify_tool("TaskOutput"), StallKind::SubAgent);
        assert_eq!(classify_tool("Agent"), StallKind::SubAgent);
        assert_eq!(classify_tool("Glob"), StallKind::Tool);
    }

    #[test]
    fn long_waits_with_their_own_timeout_extend_the_limit() {
        // 日志里的真实调用：TaskOutput block=true timeout=600000。
        let task_output = tool_allowance(
            "TaskOutput",
            r#"{"task_id":"a","block":true,"timeout":600000}"#,
        );
        assert_eq!(task_output, Some(Duration::from_secs(660)));
        assert_eq!(
            tool_allowance("TaskOutput", r#"{"task_id":"a"}"#),
            Some(Duration::from_secs(90))
        );
        let shell = tool_allowance("Shell", r#"{"command":"cargo build","timeout":600000}"#);
        assert_eq!(shell, Some(Duration::from_secs(660)));
        // 工具自己会把超出上限的 timeout 截到上限，GUI 不应等得更久。
        let clamped = tool_allowance("Shell", r#"{"command":"x","timeout":99999999}"#);
        assert_eq!(clamped, Some(Duration::from_secs(660)));
        // 没有 timeout 的命令用工具默认值 120s + 宽限。
        assert_eq!(
            tool_allowance("Shell", r#"{"command":"dir"}"#),
            Some(Duration::from_secs(180))
        );
        // 普通工具/子智能体启动不延长。

        assert_eq!(tool_allowance("Glob", "{}"), None);
        assert_eq!(tool_allowance("Agent", "{}"), None);
        assert_eq!(
            tool_allowance("Shell", "not json"),
            Some(Duration::from_secs(180))
        );
    }

    #[test]
    fn limit_follows_in_flight_tools_and_resets_when_they_finish() {
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        assert_eq!(tools.limit(base), base);
        tools.begin("t1", "TaskOutput", r#"{"timeout":600000}"#);
        tools.begin("t2", "Glob", "{}");
        assert_eq!(tools.limit(base), Duration::from_secs(660));
        tools.finish("t1");
        assert_eq!(tools.limit(base), base);
        tools.finish("unknown-id");
    }

    #[test]
    fn culprit_names_the_longest_running_tool_and_is_none_for_the_model() {
        let tools = InFlightTools::default();
        assert!(
            tools.culprit().is_none(),
            "no tool in flight means the model is silent"
        );
        tools.begin("old", "mcp__cad__open", "{}");
        std::thread::sleep(Duration::from_millis(15));
        tools.begin("new", "Glob", "{}");
        let culprit = tools.culprit().unwrap();
        assert_eq!(culprit.name, "mcp__cad__open");
        assert_eq!(culprit.kind, StallKind::Mcp);
        assert!(culprit.running >= Duration::from_millis(15));
    }

    const SLICE: Duration = Duration::from_millis(500);

    /// 以 `SLICE` 为步长推进 `seconds` 秒，期间不产生任何事件。
    fn advance_silent(
        clock: &mut StallClock,
        tools: &InFlightTools,
        base: Duration,
        seconds: u64,
    ) -> bool {
        for _ in 0..(seconds * 2) {
            clock.tick(SLICE, 0, false);
            if clock.is_stalled(tools.limit(base)) {
                return true;
            }
        }
        false
    }

    #[test]
    fn task_output_wait_for_sub_agents_is_not_killed_at_180_seconds() {
        // 日志里的真实场景：主 agent 发起 TaskOutput(block, timeout=600000) 等子 agent，
        // 期间主流没有新事件。旧看门狗在 180 秒判死；现在要一直等到该工具自己的超时 + 宽限。
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        tools.begin(
            "wait",
            "TaskOutput",
            r#"{"task_id":"core-engine","block":true,"timeout":600000}"#,
        );
        let mut clock = StallClock::default();
        assert!(
            !advance_silent(&mut clock, &tools, base, 400),
            "400s of legitimate waiting must not stall"
        );
        assert!(
            !advance_silent(&mut clock, &tools, base, 250),
            "still inside 600s + grace"
        );
        assert!(
            advance_silent(&mut clock, &tools, base, 30),
            "past 660s it is genuinely stuck"
        );
    }

    #[test]
    fn silence_with_no_tool_in_flight_still_stalls_at_the_base_limit() {
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        let mut clock = StallClock::default();
        assert!(!advance_silent(&mut clock, &tools, base, 170));
        assert!(advance_silent(&mut clock, &tools, base, 20));
        assert!(
            tools.culprit().is_none(),
            "no tool running means the model is silent"
        );
    }

    #[test]
    fn events_from_busy_sub_agents_keep_the_main_wait_alive() {
        // 子 agent 持续产出事件时，主流的静默计时每次都清零，等多久都不会被判死。
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        tools.begin("wait", "TaskOutput", r#"{"timeout":600000}"#);
        let mut clock = StallClock::default();
        let mut last_event = 0u64;
        for second in 1..=1_800u64 {
            // 每 10 秒来一个事件。
            if second % 10 == 0 {
                last_event += 1;
            }
            clock.tick(Duration::from_secs(1), last_event, false);
            assert!(
                !clock.is_stalled(tools.limit(base)),
                "stalled at {second}s despite events"
            );
        }
    }

    #[test]
    fn permission_wait_pauses_the_clock_and_is_reported_separately() {
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        let mut clock = StallClock::default();
        for _ in 0..600 {
            clock.tick(Duration::from_secs(1), 0, true);
        }
        assert!(
            !clock.is_stalled(tools.limit(base)),
            "600s waiting for the user is not a stall"
        );
        assert_eq!(clock.waited_for_permission(), Duration::from_secs(600));
    }

    #[test]
    fn concurrent_waits_use_the_longest_allowance_and_shrink_when_it_finishes() {
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        tools.begin("short", "TaskOutput", r#"{"timeout":30000}"#);
        tools.begin("long", "TaskOutput", r#"{"timeout":600000}"#);
        tools.begin(
            "cmd",
            "Shell",
            r#"{"command":"cargo build","timeout":300000}"#,
        );
        assert_eq!(tools.limit(base), Duration::from_secs(660));
        tools.finish("long");
        // 剩下 Shell 的 300s + 60s 宽限。
        assert_eq!(tools.limit(base), Duration::from_secs(360));
        tools.finish("cmd");
        assert_eq!(tools.limit(base), Duration::from_secs(90).max(base));
        tools.finish("short");
        assert_eq!(tools.limit(base), base);
    }

    #[test]
    fn mcp_calls_get_their_own_300s_timeout_and_are_named_when_stuck() {
        // MCP 调用自己的超时是 300 秒（> 180 秒基础时限）：合法的 4 分钟调用不能被误杀；
        // 真正卡住时要点名是 MCP，而不是模型或命令行。
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        tools.begin("m1", "mcp__cad__open", "{}");
        assert_eq!(tools.limit(base), Duration::from_secs(360));
        let mut clock = StallClock::default();
        assert!(
            !advance_silent(&mut clock, &tools, base, 240),
            "a legitimate 4-minute MCP call"
        );
        assert!(
            advance_silent(&mut clock, &tools, base, 130),
            "stuck past 300s + grace"
        );
        let culprit = tools.culprit().unwrap();
        assert_eq!(culprit.kind, StallKind::Mcp);
        assert_eq!(culprit.kind.message_key(), "gui.queryStalled.mcp");
        assert_eq!(culprit.name, "mcp__cad__open");
    }

    #[test]
    fn a_stuck_shell_command_is_named_as_a_command_not_as_mcp_or_model() {
        let base = Duration::from_secs(180);
        let tools = InFlightTools::default();
        tools.begin("s1", "Shell", r#"{"command":"sleep 9999","timeout":60000}"#);
        let mut clock = StallClock::default();
        // timeout 60s + 60s 宽限 = 120s，比基础 180s 还短：以更大的基础时限为准。
        assert_eq!(tools.limit(base), base);
        assert!(advance_silent(&mut clock, &tools, base, 200));
        assert_eq!(tools.culprit().unwrap().kind, StallKind::Shell);
    }

    #[test]
    fn every_kind_has_a_distinct_message_key() {
        let keys: std::collections::BTreeSet<_> = [
            StallKind::Model,
            StallKind::Mcp,
            StallKind::Shell,
            StallKind::SubAgent,
            StallKind::Tool,
        ]
        .into_iter()
        .map(StallKind::message_key)
        .collect();
        assert_eq!(keys.len(), 5);
    }
}
