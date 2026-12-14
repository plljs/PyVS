//! Doom-Loop 检测与恢复。
//!
//! 学习 OpenDev 的 doom_loop.rs，检测重复的工具调用循环并提供恢复策略。
//!
//! ## 优化（v2.0）
//! - 使用完整 args 哈希替代简化哈希，减少误判
//! - 支持自定义敏感参数忽略（如随机ID、时间戳）
//! - 增加统计信息用于调试

use blake3::Hasher;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Doom-Loop 检测动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoomLoopAction {
    /// 无动作。
    None,
    /// 重定向（第一次检测）- 注入引导消息。
    Redirect,
    /// 通知用户（第二次检测）。
    Notify,
    /// 强制停止（第三次检测）。
    ForceStop,
}

/// 恢复动作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecoveryAction {
    /// 注入提示消息。
    Nudge(String),
    /// 回退一步。
    StepBack(String),
    /// 压缩上下文。
    CompactContext,
}

/// Doom-Loop 检测统计。
#[derive(Debug, Clone, Default)]
pub struct DoomLoopStats {
    /// 检测到的循环次数。
    pub cycles_detected: usize,
    /// 最大循环长度。
    pub max_cycle_len: usize,
    /// 指纹总数。
    pub total_fingerprints: usize,
}

/// Doom-Loop 检测器。
///
/// 检测重复的工具调用模式（1-step、2-step、3-step 循环）。
/// 当连续检测到相同模式重复 3 次以上时触发。
///
/// ## 指纹算法
/// 使用 blake3 哈希算法对完整 args 进行哈希，确保相同参数产生相同指纹。
/// 对参数中的随机性字段（如 UUID、时间戳）进行规范化处理，避免误判。
pub struct DoomLoopDetector {
    /// 最近工具调用的指纹（最多保留 20 条）。
    recent: VecDeque<String>,
    /// 提示计数。
    nudge_count: usize,
    /// 统计信息。
    stats: DoomLoopStats,
    /// 敏感参数列表（这些参数在哈希时会被忽略）。
    sensitive_params: Vec<String>,
}

// ============================================================================
// 常量配置
// ============================================================================

/// 最大循环长度（检查 1-step、2-step、3-step）。
const MAX_CYCLE_LEN: usize = 3;

/// 触发阈值（重复次数）。
const DOOM_LOOP_THRESHOLD: usize = 3;

/// 最大最近记录数。
const MAX_RECENT: usize = 20;

impl DoomLoopDetector {
    /// 创建新的检测器。
    pub fn new() -> Self {
        Self {
            recent: VecDeque::with_capacity(MAX_RECENT),
            nudge_count: 0,
            stats: DoomLoopStats::default(),
            sensitive_params: vec![
                // 常见的随机性字段（裸 `id` 不在其中，见 `is_sensitive_param`）
                "request_id".to_string(),
                "session_id".to_string(),
                "trace_id".to_string(),
                "timestamp".to_string(),
                "uuid".to_string(),
                "nonce".to_string(),
                "random".to_string(),
            ],
        }
    }

    /// 创建带有自定义敏感参数列表的检测器。
    pub fn with_sensitive_params(sensitive_params: Vec<String>) -> Self {
        let mut detector = Self::new();
        detector.sensitive_params = sensitive_params;
        detector
    }

    /// 计算工具调用的指纹。
    ///
    /// ## 指纹算法（v2.0）
    /// 1. 解析 args JSON
    /// 2. 移除敏感参数（随机ID、时间戳等）
    /// 3. 规范化剩余参数（排序键）
    /// 4. 使用 blake3 计算哈希
    /// 5. 格式：`tool_name:blake3_hash`
    fn fingerprint(&self, tool_name: &str, args: &str) -> String {
        // 尝试解析 JSON 参数
        let normalized_args = if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(args)
        {
            // 规范化参数：移除敏感字段
            self.normalize_args(&mut value);
            // 序列化为规范形式（排序键）
            serde_json::to_string(&value).unwrap_or_else(|_| args.to_string())
        } else {
            // 非 JSON 参数，直接使用原始字符串
            args.to_string()
        };

        // 使用 blake3 计算完整哈希
        let hash = Self::compute_hash(&normalized_args);
        format!("{}:{}", tool_name, hash)
    }

    /// 使用 blake3 计算字符串的哈希。
    fn compute_hash(input: &str) -> String {
        let mut hasher = Hasher::new();
        hasher.update(input.as_bytes());
        let hash = hasher.finalize();
        // 取前 16 个字符作为短哈希（足够用于循环检测）
        hash.to_hex()[..16].to_string()
    }

    /// 规范化参数：移除敏感字段，保持结构稳定。
    fn normalize_args(&self, value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                // 移除敏感参数
                let sensitive_keys: Vec<String> = map
                    .keys()
                    .filter(|k| self.is_sensitive_param(k))
                    .cloned()
                    .collect();
                for key in sensitive_keys {
                    map.remove(&key);
                }
                // 递归处理嵌套对象
                for v in map.values_mut() {
                    self.normalize_args(v);
                }
            }
            serde_json::Value::Array(arr) => {
                for v in arr {
                    self.normalize_args(v);
                }
            }
            _ => {}
        }
    }

    /// 检查参数名是否为敏感参数。
    fn is_sensitive_param(&self, key: &str) -> bool {
        let lower = key.to_lowercase();
        if self
            .sensitive_params
            .iter()
            .any(|parameter| lower == parameter.to_lowercase())
        {
            return true;
        }
        // 只剔除**明确**的随机性字段，不再按"以 id 结尾"之类的模式猜。
        //
        // 取舍：漏掉一个随机字段，后果是少报一次循环（漏报）；误剔一个有意义的字段，后果是把
        // 正常工作判成循环（误报）。`task_id`、`agent_id`、`file_id` 这类参数恰恰是区分不同调用的
        // 关键输入，旧规则把它们剔除后，对 10 个不同 `task_id` 的 `TaskOutput` 调用指纹完全相同，
        // 会被判为死循环。检测器的动作最终会升级到强制停止，所以两种错里宁可漏报。
        //
        // 裸 `id` 也**不在**名单里：真实工具里有靠它区分调用的（例如 `CronDelete{id}`、
        // `PromptReference{id}`），剔除后对不同 id 的调用指纹相同，会再次出现上面的误报。
        //
        // 代价：若某个工具每次都带一个随机的 `xxx_id`，它的指纹每次都不同，循环检测不到。
        // 需要的话用 `with_sensitive_params` 为具体工具追加。
        matches!(
            lower.as_str(),
            "request_id"
                | "requestid"
                | "trace_id"
                | "traceid"
                | "session_id"
                | "sessionid"
                | "timestamp"
                | "ts"
                | "uuid"
                | "nonce"
                | "random"
                | "seed"
        )
    }

    /// 检查工具调用是否形成 doom loop。
    ///
    /// 返回 (动作, 警告消息)。
    pub fn check(&mut self, tool_calls: &[serde_json::Value]) -> (DoomLoopAction, String) {
        // 对每个工具调用只保存稳定指纹，不把完整参数留在检测队列中。
        // 为每个工具调用生成指纹
        for tc in tool_calls {
            let name = tc
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("unknown");
            let args = tc
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|a| a.as_str())
                .unwrap_or("");
            let fp = self.fingerprint(name, args);
            self.recent.push_back(fp);
            self.stats.total_fingerprints += 1;
        }

        // 队列只保留最近窗口，既限制内存，也让检测聚焦当前行为。
        // 保持最大记录数
        while self.recent.len() > MAX_RECENT {
            self.recent.pop_front();
        }

        // 不足以构成三次重复前缀时，直接返回，避免过早误报。
        // 检查循环模式
        if self.recent.len() < DOOM_LOOP_THRESHOLD {
            return (DoomLoopAction::None, String::new());
        }

        // 检查尾部是否存在重复循环
        for cycle_len in 1..=MAX_CYCLE_LEN {
            let required = cycle_len * DOOM_LOOP_THRESHOLD;
            let tail_len = self.recent.len();
            if tail_len < required {
                continue;
            }

            // 只比较队列尾部，确保检测的是最近连续发生的循环，而不是历史偶发重复。
            // 获取尾部片段
            let tail: Vec<_> = self.recent.iter().skip(tail_len - required).collect();
            let segment = &tail[..required];
            let pattern = &segment[..cycle_len];

            // 从短到长尝试 1/2/3 步模式，命中后按连续提示次数升级处置动作。
            // 检查是否为循环
            let is_cycle = segment.iter().enumerate().all(|(i, fp)| {
                let expected_pattern_idx = i % cycle_len;
                *fp == pattern[expected_pattern_idx]
            });

            if is_cycle {
                self.nudge_count += 1;
                self.stats.cycles_detected += 1;
                self.stats.max_cycle_len = self.stats.max_cycle_len.max(cycle_len);

                // 第一次检测引导改路，第二次要求回退，第三次停止，避免无限恢复循环。
                let action = match self.nudge_count {
                    1 => DoomLoopAction::Redirect,
                    2 => DoomLoopAction::Notify,
                    _ => DoomLoopAction::ForceStop,
                };

                // 警告只展示截断后的指纹，避免把完整参数写入日志或提示上下文。
                // 截断指纹显示，避免日志过长
                let pattern_str = pattern
                    .iter()
                    .map(|s| {
                        let s = s.as_str();
                        if s.chars().count() > 40 {
                            format!("{}...", s.chars().take(37).collect::<String>())
                        } else {
                            s.to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let warning = format!(
                    "Doom loop detected (nudge {}): {}-step cycle repeating: [{}]",
                    self.nudge_count, cycle_len, pattern_str
                );

                return (action, warning);
            }
        }

        (DoomLoopAction::None, String::new())
    }

    /// 根据动作获取恢复策略。
    pub fn recovery_action(&self, action: &DoomLoopAction) -> RecoveryAction {
        // 恢复策略按严重程度递进：改路、回退，最后压缩上下文并由 runner 停止。
        match action {
            DoomLoopAction::Redirect => RecoveryAction::Nudge(
                "You appear to be stuck in a repetitive pattern. Try a different approach."
                    .to_string(),
            ),
            DoomLoopAction::Notify => RecoveryAction::StepBack(
                "The loop is persisting. Step back and reconsider the overall strategy."
                    .to_string(),
            ),
            DoomLoopAction::ForceStop => RecoveryAction::CompactContext,
            DoomLoopAction::None => RecoveryAction::Nudge(String::new()),
        }
    }

    /// 重置检测器状态。
    pub fn reset(&mut self) {
        self.recent.clear();
        self.nudge_count = 0;
        // 保留统计信息用于调试
    }

    /// 获取最近指纹数量。
    pub fn len(&self) -> usize {
        self.recent.len()
    }

    /// 检查是否为空。
    pub fn is_empty(&self) -> bool {
        self.recent.is_empty()
    }

    /// 获取提示计数。
    pub fn nudge_count(&self) -> usize {
        self.nudge_count
    }

    /// 获取统计信息。
    pub fn stats(&self) -> &DoomLoopStats {
        &self.stats
    }

    /// 完全重置（包括统计信息）。
    pub fn full_reset(&mut self) {
        self.reset();
        self.stats = DoomLoopStats::default();
    }
}

impl Default for DoomLoopDetector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_tool_call(name: &str, args: &str) -> serde_json::Value {
        json!({
            "function": {
                "name": name,
                "arguments": args
            }
        })
    }

    #[test]
    fn no_detection_for_varied_calls() {
        let mut detector = DoomLoopDetector::new();

        let calls = vec![
            make_tool_call("Read", "src/main.rs"),
            make_tool_call("Grep", "pattern"),
            make_tool_call("Bash", "cargo build"),
        ];

        let (action, _) = detector.check(&calls);
        assert_eq!(action, DoomLoopAction::None);
    }

    #[test]
    fn detects_one_step_cycle() {
        let mut detector = DoomLoopDetector::new();

        // 创建 3 次重复的工具调用
        let repeated = make_tool_call("Bash", "cargo test");
        for _ in 0..DOOM_LOOP_THRESHOLD {
            let (action, _) = detector.check(&[repeated.clone()]);
            // 第一次两次应该是 Redirect/Notify
            if detector.nudge_count() == 1 {
                assert_eq!(action, DoomLoopAction::Redirect);
            } else if detector.nudge_count() == 2 {
                assert_eq!(action, DoomLoopAction::Notify);
            } else if detector.nudge_count() >= 3 {
                assert_eq!(action, DoomLoopAction::ForceStop);
            }
        }
    }

    #[test]
    fn fingerprint_is_stable_for_same_args() {
        let detector = DoomLoopDetector::new();
        let fp1 = detector.fingerprint("Read", r#"{"path": "src/lib.rs"}"#);
        let fp2 = detector.fingerprint("Read", r#"{"path": "src/lib.rs"}"#);
        assert_eq!(fp1, fp2);
        assert!(fp1.starts_with("Read:"));
        // 验证使用哈希而非原始字符串
        assert!(fp1.len() < 50); // tool_name + 16字符哈希
    }

    #[test]
    fn fingerprint_ignores_sensitive_params() {
        // 相同参数但不同随机ID应该产生相同指纹
        let detector = DoomLoopDetector::new();
        let fp1 = detector.fingerprint(
            "Bash",
            r#"{"command": "git status", "request_id": "abc123", "timestamp": 12345}"#,
        );
        let fp2 = detector.fingerprint(
            "Bash",
            r#"{"command": "git status", "request_id": "xyz789", "timestamp": 67890}"#,
        );
        assert_eq!(fp1, fp2);
    }

    #[test]
    fn fingerprint_different_for_different_args() {
        let detector = DoomLoopDetector::new();
        let fp1 = detector.fingerprint("Read", r#"{"path": "src/lib.rs"}"#);
        let fp2 = detector.fingerprint("Read", r#"{"path": "src/main.rs"}"#);
        assert_ne!(fp1, fp2);
    }

    #[test]
    fn fingerprint_handles_long_args() {
        let long_args = "a".repeat(1000);
        let fp = DoomLoopDetector::new().fingerprint("Bash", &long_args);
        // 哈希后长度固定，不会随输入长度增长
        assert!(fp.len() < 30); // tool_name + 固定长度哈希
    }

    #[test]
    fn fingerprint_handles_non_json_args() {
        // 非 JSON 参数也能正常工作
        let fp = DoomLoopDetector::new().fingerprint("Read", "src/lib.rs");
        assert!(fp.starts_with("Read:"));
    }

    #[test]
    fn reset_clears_state() {
        let mut detector = DoomLoopDetector::new();

        let calls = vec![make_tool_call("Read", "test")];
        detector.check(&calls);
        assert!(!detector.is_empty());

        detector.reset();
        assert!(detector.is_empty());
        assert_eq!(detector.nudge_count(), 0);
    }

    #[test]
    fn full_reset_clears_stats() {
        let mut detector = DoomLoopDetector::new();

        // 触发循环检测
        let repeated = make_tool_call("Bash", "cargo test");
        for _ in 0..DOOM_LOOP_THRESHOLD + 1 {
            detector.check(&[repeated.clone()]);
        }

        assert!(detector.stats().cycles_detected > 0);

        detector.full_reset();
        assert!(detector.is_empty());
        assert_eq!(detector.nudge_count(), 0);
        assert_eq!(detector.stats().cycles_detected, 0);
    }

    #[test]
    fn recovery_action_for_redirect() {
        let detector = DoomLoopDetector::new();
        let action = detector.recovery_action(&DoomLoopAction::Redirect);
        assert!(matches!(action, RecoveryAction::Nudge(_)));
    }

    #[test]
    fn recovery_action_for_force_stop() {
        let detector = DoomLoopDetector::new();
        let action = detector.recovery_action(&DoomLoopAction::ForceStop);
        assert_eq!(action, RecoveryAction::CompactContext);
    }

    #[test]
    fn stats_tracking() {
        let mut detector = DoomLoopDetector::new();

        // 添加多个不同的工具调用
        for i in 0..10 {
            let call = make_tool_call("Read", &format!("file{}.rs", i));
            detector.check(&[call]);
        }

        assert_eq!(detector.stats().total_fingerprints, 10);
    }

    #[test]
    fn two_step_cycle_detection() {
        let mut detector = DoomLoopDetector::new();

        // 创建 2-step 循环：Read -> Bash -> Read -> Bash ...
        let read_call = make_tool_call("Read", "src/test.rs");
        let bash_call = make_tool_call("Bash", "cargo test");

        // 执行 6 次循环（2-step * 3 = 6）
        for _ in 0..DOOM_LOOP_THRESHOLD {
            detector.check(&[read_call.clone()]);
            detector.check(&[bash_call.clone()]);
        }

        // 应该检测到 2-step 循环
        let stats = detector.stats();
        assert!(stats.cycles_detected > 0);
        assert_eq!(stats.max_cycle_len, 2);
    }

    #[test]
    fn with_sensitive_params_custom() {
        let detector = DoomLoopDetector::with_sensitive_params(vec![
            "custom_id".to_string(),
            "my_nonce".to_string(),
        ]);

        // 自定义敏感参数应该被忽略
        let fp1 = detector.fingerprint("CustomTool", r#"{"data": "test", "custom_id": "abc"}"#);
        let fp2 = detector.fingerprint("CustomTool", r#"{"data": "test", "custom_id": "xyz"}"#);
        assert_eq!(fp1, fp2);
    }

    /// 区分调用的参数不能被当成随机字段剔除。
    /// 旧规则把任何以 `id` 结尾的参数名都当作随机值，于是对 10 个不同 `task_id` 的
    /// `TaskOutput` 调用指纹完全相同，会被当成"同一调用重复 10 次"判为死循环。
    #[test]
    fn calls_distinguished_by_an_id_like_parameter_are_not_the_same_call() {
        let detector = DoomLoopDetector::new();
        for key in [
            "id",
            "task_id",
            "agent_id",
            "file_id",
            "tool_use_id",
            "user_id",
            "taskId",
            "paid",
        ] {
            let a = detector.fingerprint("Tool", &format!(r#"{{"{key}": "one"}}"#));
            let b = detector.fingerprint("Tool", &format!(r#"{{"{key}": "two"}}"#));
            assert_ne!(
                a, b,
                "`{key}` distinguishes calls and must stay in the fingerprint"
            );
        }
    }

    #[test]
    fn polling_different_tasks_is_not_a_doom_loop() {
        let mut detector = DoomLoopDetector::new();
        let mut last = DoomLoopAction::None;
        for n in 0..12 {
            let call = make_tool_call(
                "TaskOutput",
                &format!(r#"{{"task_id": "task-{n}", "block": true}}"#),
            );
            last = detector.check(&[call]).0;
            assert_eq!(
                last,
                DoomLoopAction::None,
                "call {n} is a different task, not a repeat"
            );
        }
        assert_eq!(last, DoomLoopAction::None);
        assert_eq!(detector.stats().cycles_detected, 0);
    }

    /// 收紧规则后，真正重复的同一次调用仍然会被检测到（不能因为修误报而放过真循环）。
    #[test]
    fn repeating_the_same_task_poll_is_still_detected() {
        let mut detector = DoomLoopDetector::new();
        let call = make_tool_call("TaskOutput", r#"{"task_id": "task-1", "block": true}"#);
        let mut actions = Vec::new();
        for _ in 0..4 {
            actions.push(detector.check(std::slice::from_ref(&call)).0);
        }
        assert!(
            actions.iter().any(|action| *action != DoomLoopAction::None),
            "{actions:?}"
        );
    }

    /// 明确的随机性字段仍然被忽略（精确名单 + 大小写不敏感）。
    #[test]
    fn explicit_random_fields_are_still_ignored_case_insensitively() {
        let detector = DoomLoopDetector::new();
        for key in [
            "request_id",
            "REQUEST_ID",
            "Trace_Id",
            "session_id",
            "uuid",
            "nonce",
            "timestamp",
        ] {
            let a = detector.fingerprint("Tool", &format!(r#"{{"x": 1, "{key}": "aaa"}}"#));
            let b = detector.fingerprint("Tool", &format!(r#"{{"x": 1, "{key}": "bbb"}}"#));
            assert_eq!(
                a, b,
                "`{key}` is an explicit random field and must be ignored"
            );
        }
    }
}
