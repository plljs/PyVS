//! Hooks 等价组件。
//!
//! 提供 TypeScript hooks 的 Rust 等价实现。

use std::time::{Duration, Instant};

/// 双击检测状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoublePressState {
    /// 上次按键时间。
    last_press: Option<Instant>,
    /// 双击间隔。
    threshold: Duration,
    /// 是否双击。
    pub is_double: bool,
}

impl DoublePressState {
    /// 创建双击检测。
    pub fn new(threshold_ms: u64) -> Self {
        Self {
            last_press: None,
            threshold: Duration::from_millis(threshold_ms),
            is_double: false,
        }
    }

    /// 记录按键。
    pub fn press(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last_press
            && now.duration_since(last) <= self.threshold
        {
            self.is_double = true;
            self.last_press = None;
            return;
        }
        self.last_press = Some(now);
        self.is_double = false;
    }

    /// 重置。
    pub fn reset(&mut self) {
        self.last_press = None;
        self.is_double = false;
    }
}

/// 经过时间计时器。
#[derive(Debug, Clone)]
pub struct ElapsedTimer {
    /// 开始时间。
    start: Instant,
    /// 是否暂停。
    paused: bool,
    /// 暂停时的累计时间。
    accumulated: Duration,
}

impl ElapsedTimer {
    /// 创建计时器。
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            paused: false,
            accumulated: Duration::ZERO,
        }
    }

    /// 获取经过时间。
    pub fn elapsed(&self) -> Duration {
        if self.paused {
            self.accumulated
        } else {
            self.accumulated + self.start.elapsed()
        }
    }

    /// 暂停。
    pub fn pause(&mut self) {
        if !self.paused {
            self.accumulated += self.start.elapsed();
            self.paused = true;
        }
    }

    /// 恢复。
    pub fn resume(&mut self) {
        if self.paused {
            self.start = Instant::now();
            self.paused = false;
        }
    }

    /// 重置。
    pub fn reset(&mut self) {
        self.start = Instant::now();
        self.accumulated = Duration::ZERO;
        self.paused = false;
    }

    /// 格式化为可读字符串。
    pub fn format(&self) -> String {
        let d = self.elapsed();
        let secs = d.as_secs();
        if secs < 60 {
            format!("{}s", secs)
        } else if secs < 3600 {
            format!("{}m {}s", secs / 60, secs % 60)
        } else {
            format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
        }
    }
}

impl Default for ElapsedTimer {
    fn default() -> Self {
        Self::new()
    }
}

/// 选择时复制状态。
#[derive(Debug, Clone)]
pub struct CopyOnSelectState {
    /// 是否启用。
    pub enabled: bool,
    /// 最后复制的内容。
    pub last_copied: Option<String>,
}

impl CopyOnSelectState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            enabled: false,
            last_copied: None,
        }
    }

    /// 切换启用。
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
    }

    /// 复制选中文本。
    pub fn copy(&mut self, text: &str) {
        if self.enabled {
            self.last_copied = Some(text.to_string());
        }
    }
}

impl Default for CopyOnSelectState {
    fn default() -> Self {
        Self::new()
    }
}

/// 防抖状态。
#[derive(Debug, Clone)]
pub struct DebounceState {
    /// 上次触发时间。
    last_trigger: Option<Instant>,
    /// 防抖延迟。
    delay: Duration,
    /// 待执行的值。
    pub pending: Option<String>,
}

impl DebounceState {
    /// 创建防抖。
    pub fn new(delay_ms: u64) -> Self {
        Self {
            last_trigger: None,
            delay: Duration::from_millis(delay_ms),
            pending: None,
        }
    }

    /// 输入值。
    pub fn input(&mut self, value: String) {
        self.last_trigger = Some(Instant::now());
        self.pending = Some(value);
    }

    /// 检查是否应该执行。
    pub fn should_fire(&self) -> bool {
        if let Some(last) = self.last_trigger {
            last.elapsed() >= self.delay && self.pending.is_some()
        } else {
            false
        }
    }

    /// 取出待执行的值。
    pub fn take(&mut self) -> Option<String> {
        if self.should_fire() {
            self.last_trigger = None;
            self.pending.take()
        } else {
            None
        }
    }
}

/// 节流状态。
#[derive(Debug, Clone)]
pub struct ThrottleState {
    /// 上次执行时间。
    last_run: Option<Instant>,
    /// 节流间隔。
    interval: Duration,
}

impl ThrottleState {
    /// 创建节流。
    pub fn new(interval_ms: u64) -> Self {
        Self {
            last_run: None,
            interval: Duration::from_millis(interval_ms),
        }
    }

    /// 尝试执行。返回 true 表示允许执行。
    pub fn try_run(&mut self) -> bool {
        let now = Instant::now();
        if let Some(last) = self.last_run
            && now.duration_since(last) < self.interval
        {
            return false;
        }
        self.last_run = Some(now);
        true
    }
}

/// 重试状态。
#[derive(Debug, Clone)]
pub struct RetryState {
    /// 当前重试次数。
    pub attempts: u32,
    /// 最大重试次数。
    pub max_attempts: u32,
    /// 基础延迟。
    pub base_delay: Duration,
    /// 当前延迟（指数退避）。
    pub current_delay: Duration,
}

impl RetryState {
    /// 创建重试状态。
    pub fn new(max_attempts: u32, base_delay_ms: u64) -> Self {
        Self {
            attempts: 0,
            max_attempts,
            base_delay: Duration::from_millis(base_delay_ms),
            current_delay: Duration::from_millis(base_delay_ms),
        }
    }

    /// 是否可以重试。
    pub fn can_retry(&self) -> bool {
        self.attempts < self.max_attempts
    }

    /// 记录失败并获取下次延迟。
    pub fn record_failure(&mut self) -> Option<Duration> {
        if self.can_retry() {
            self.attempts += 1;
            let delay = self.current_delay;
            self.current_delay *= 2;
            Some(delay)
        } else {
            None
        }
    }

    /// 重置。
    pub fn reset(&mut self) {
        self.attempts = 0;
        self.current_delay = self.base_delay;
    }
}

/// 闪烁状态（光标闪烁等）。
#[derive(Debug, Clone)]
pub struct BlinkState {
    /// 是否可见。
    pub visible: bool,
    /// 闪烁间隔。
    interval: Duration,
    /// 上次切换时间。
    last_toggle: Instant,
}

impl BlinkState {
    /// 创建。
    pub fn new(interval_ms: u64) -> Self {
        Self {
            visible: true,
            interval: Duration::from_millis(interval_ms),
            last_toggle: Instant::now(),
        }
    }

    /// 推进状态。
    pub fn tick(&mut self) {
        if self.last_toggle.elapsed() >= self.interval {
            self.visible = !self.visible;
            self.last_toggle = Instant::now();
        }
    }

    /// 重置（使可见）。
    pub fn reset(&mut self) {
        self.visible = true;
        self.last_toggle = Instant::now();
    }
}

/// 输入缓冲状态。
#[derive(Debug, Clone)]
pub struct InputBufferState {
    /// 缓冲内容。
    pub buffer: String,
    /// 光标位置。
    pub cursor: usize,
    /// 最大长度。
    pub max_length: usize,
}

impl InputBufferState {
    /// 创建。
    pub fn new(max_length: usize) -> Self {
        Self {
            buffer: String::new(),
            cursor: 0,
            max_length,
        }
    }

    /// 插入字符。
    pub fn insert(&mut self, ch: char) {
        if self.buffer.len() < self.max_length {
            self.buffer.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
        }
    }

    /// 删除光标前的字符。
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let prev = self.buffer[..self.cursor]
                .chars()
                .last()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
            self.cursor -= prev;
            self.buffer.remove(self.cursor);
        }
    }

    /// 清空缓冲。
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.cursor = 0;
    }

    /// 获取内容。
    pub fn content(&self) -> &str {
        &self.buffer
    }
}

/// 命令队列状态。
#[derive(Debug, Clone)]
pub struct CommandQueueState {
    /// 待执行命令队列。
    queue: Vec<String>,
    /// 是否正在处理。
    pub processing: bool,
}

impl CommandQueueState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            queue: Vec::new(),
            processing: false,
        }
    }

    /// 入队命令。
    pub fn enqueue(&mut self, cmd: String) {
        self.queue.push(cmd);
    }

    /// 出队命令。
    pub fn dequeue(&mut self) -> Option<String> {
        self.queue.pop()
    }

    /// 队列是否为空。
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// 队列长度。
    pub fn len(&self) -> usize {
        self.queue.len()
    }
}

impl Default for CommandQueueState {
    fn default() -> Self {
        Self::new()
    }
}

/// 队列处理器状态。
#[derive(Debug, Clone)]
pub struct QueueProcessorState {
    /// 处理间隔。
    interval: Duration,
    /// 上次处理时间。
    last_process: Instant,
    /// 是否启用。
    pub enabled: bool,
}

impl QueueProcessorState {
    /// 创建。
    pub fn new(interval_ms: u64) -> Self {
        Self {
            interval: Duration::from_millis(interval_ms),
            last_process: Instant::now(),
            enabled: true,
        }
    }

    /// 是否应该处理。
    pub fn should_process(&self) -> bool {
        self.enabled && self.last_process.elapsed() >= self.interval
    }

    /// 标记已处理。
    pub fn mark_processed(&mut self) {
        self.last_process = Instant::now();
    }
}

/// 超时状态。
#[derive(Debug, Clone)]
pub struct TimeoutState {
    /// 超时时间。
    timeout: Duration,
    /// 开始时间。
    start: Instant,
    /// 是否已触发。
    pub fired: bool,
}

impl TimeoutState {
    /// 创建。
    pub fn new(timeout_ms: u64) -> Self {
        Self {
            timeout: Duration::from_millis(timeout_ms),
            start: Instant::now(),
            fired: false,
        }
    }

    /// 检查是否超时。
    pub fn check(&mut self) -> bool {
        if !self.fired && self.start.elapsed() >= self.timeout {
            self.fired = true;
            true
        } else {
            false
        }
    }

    /// 重置。
    pub fn reset(&mut self) {
        self.start = Instant::now();
        self.fired = false;
    }
}

/// 最小显示时间状态。
#[derive(Debug, Clone)]
pub struct MinDisplayTimeState {
    /// 最小显示时间。
    min_time: Duration,
    /// 开始时间。
    start: Instant,
    /// 是否完成。
    pub done: bool,
}

impl MinDisplayTimeState {
    /// 创建。
    pub fn new(min_time_ms: u64) -> Self {
        Self {
            min_time: Duration::from_millis(min_time_ms),
            start: Instant::now(),
            done: false,
        }
    }

    /// 标记完成并检查是否可以隐藏。
    pub fn finish(&mut self) -> bool {
        self.done = true;
        self.start.elapsed() >= self.min_time
    }

    /// 是否可以隐藏。
    pub fn can_hide(&self) -> bool {
        self.done && self.start.elapsed() >= self.min_time
    }
}

/// 箭头键历史导航状态。
#[derive(Debug, Clone)]
pub struct ArrowKeyHistoryState {
    /// 历史记录。
    pub history: Vec<String>,
    /// 当前索引。
    pub index: Option<usize>,
    /// 临时输入（导航时保存当前输入）。
    pub temp_input: Option<String>,
}

impl ArrowKeyHistoryState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            history: Vec::new(),
            index: None,
            temp_input: None,
        }
    }

    /// 添加历史记录。
    pub fn push(&mut self, entry: String) {
        if self.history.last() != Some(&entry) {
            self.history.push(entry);
        }
    }

    /// 上箭头（历史后退）。
    pub fn up(&mut self, current_input: &str) -> Option<&str> {
        if self.history.is_empty() {
            return None;
        }
        let new_index = match self.index {
            None => self.history.len() - 1,
            Some(0) => return None,
            Some(i) => i - 1,
        };
        if self.index.is_none() {
            self.temp_input = Some(current_input.to_string());
        }
        self.index = Some(new_index);
        Some(&self.history[new_index])
    }

    /// 下箭头（历史前进）。
    pub fn down(&mut self) -> Option<&str> {
        match self.index {
            None => None,
            Some(i) if i >= self.history.len() - 1 => {
                self.index = None;
                self.temp_input.as_deref()
            }
            Some(i) => {
                self.index = Some(i + 1);
                Some(&self.history[i + 1])
            }
        }
    }

    /// 重置导航。
    pub fn reset(&mut self) {
        self.index = None;
        self.temp_input = None;
    }
}

impl Default for ArrowKeyHistoryState {
    fn default() -> Self {
        Self::new()
    }
}

/// 调度任务状态。
#[derive(Debug, Clone)]
pub struct ScheduledTaskEntry {
    /// 任务 ID。
    pub id: String,
    /// 任务描述。
    pub description: String,
    /// Cron 表达式。
    pub cron: String,
    /// 是否启用。
    pub enabled: bool,
    /// 上次执行时间。
    pub last_run: Option<Instant>,
    /// 下次执行时间。
    pub next_run: Option<Instant>,
}

/// 调度任务管理状态。
#[derive(Debug, Clone)]
pub struct ScheduledTasksState {
    /// 任务列表。
    pub tasks: Vec<ScheduledTaskEntry>,
    /// 选中索引。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
}

impl ScheduledTasksState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            tasks: Vec::new(),
            selected: 0,
            open: false,
        }
    }

    /// 添加任务。
    pub fn add_task(&mut self, task: ScheduledTaskEntry) {
        self.tasks.push(task);
    }

    /// 删除选中任务。
    pub fn remove_selected(&mut self) {
        if self.selected < self.tasks.len() {
            self.tasks.remove(self.selected);
            if self.selected >= self.tasks.len() && !self.tasks.is_empty() {
                self.selected = self.tasks.len() - 1;
            }
        }
    }

    /// 切换选中任务的启用状态。
    pub fn toggle_selected(&mut self) {
        if let Some(task) = self.tasks.get_mut(self.selected) {
            task.enabled = !task.enabled;
        }
    }
}

impl Default for ScheduledTasksState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_press_basic() {
        let mut state = DoublePressState::new(300);
        state.press();
        assert!(!state.is_double);
        state.press();
        assert!(state.is_double);
    }

    #[test]
    fn double_press_reset() {
        let mut state = DoublePressState::new(300);
        state.press();
        state.reset();
        state.press();
        assert!(!state.is_double);
    }

    #[test]
    fn elapsed_timer_basic() {
        let timer = ElapsedTimer::new();
        let _ = timer.elapsed();
        let _ = timer.format();
    }

    #[test]
    fn elapsed_timer_pause_resume() {
        let mut timer = ElapsedTimer::new();
        timer.pause();
        let d1 = timer.elapsed();
        timer.resume();
        let d2 = timer.elapsed();
        // 恢复后，经过时间应大于等于暂停时长
        assert!(d2 >= d1);
    }

    #[test]
    fn elapsed_timer_format() {
        let timer = ElapsedTimer::new();
        let s = timer.format();
        assert!(s.contains("s"));
    }

    #[test]
    fn copy_on_select() {
        let mut state = CopyOnSelectState::new();
        state.toggle();
        assert!(state.enabled);
        state.copy("test");
        assert_eq!(state.last_copied.as_deref(), Some("test"));
    }

    #[test]
    fn copy_on_select_disabled() {
        let mut state = CopyOnSelectState::new();
        state.copy("test");
        assert!(state.last_copied.is_none());
    }

    #[test]
    fn debounce_input() {
        let mut state = DebounceState::new(100);
        state.input("test".to_string());
        assert!(!state.should_fire()); // Not enough time passed
    }

    #[test]
    fn throttle_try_run() {
        let mut state = ThrottleState::new(100);
        assert!(state.try_run());
        assert!(!state.try_run()); // Too soon
    }

    #[test]
    fn retry_state() {
        let mut state = RetryState::new(3, 100);
        assert!(state.can_retry());
        state.record_failure();
        assert_eq!(state.attempts, 1);
        state.record_failure();
        state.record_failure();
        assert!(!state.can_retry());
    }

    #[test]
    fn retry_state_reset() {
        let mut state = RetryState::new(3, 100);
        state.record_failure();
        state.reset();
        assert_eq!(state.attempts, 0);
    }

    #[test]
    fn blink_state() {
        let mut state = BlinkState::new(500);
        assert!(state.visible);
        state.tick();
        // 是否切换取决于时序，结果可能不同
        state.reset();
        assert!(state.visible);
    }

    #[test]
    fn input_buffer() {
        let mut state = InputBufferState::new(100);
        state.insert('h');
        state.insert('i');
        assert_eq!(state.content(), "hi");
        state.backspace();
        assert_eq!(state.content(), "h");
        state.clear();
        assert_eq!(state.content(), "");
    }

    #[test]
    fn command_queue() {
        let mut state = CommandQueueState::new();
        assert!(state.is_empty());
        state.enqueue("cmd1".to_string());
        state.enqueue("cmd2".to_string());
        assert_eq!(state.len(), 2);
        assert_eq!(state.dequeue(), Some("cmd2".to_string()));
        assert_eq!(state.dequeue(), Some("cmd1".to_string()));
        assert!(state.is_empty());
    }

    #[test]
    fn queue_processor() {
        let mut state = QueueProcessorState::new(0);
        assert!(state.should_process());
        state.mark_processed();
        // After mark_processed, last_process is updated, so should_process
        // returns true again only if interval has elapsed (0ms = always)
        assert!(state.should_process());
    }

    #[test]
    fn timeout_state() {
        let mut state = TimeoutState::new(0); // Immediate timeout
        assert!(state.check());
        assert!(state.fired);
        assert!(!state.check()); // Already fired
        state.reset();
        assert!(!state.fired);
    }

    #[test]
    fn min_display_time() {
        let mut state = MinDisplayTimeState::new(0); // No minimum
        assert!(!state.can_hide());
        let can_hide = state.finish();
        assert!(can_hide);
        assert!(state.can_hide());
    }

    #[test]
    fn arrow_key_history() {
        let mut state = ArrowKeyHistoryState::new();
        state.push("first".to_string());
        state.push("second".to_string());
        state.push("third".to_string());

        // 从底部向上
        let result = state.up("current");
        assert_eq!(result, Some("third"));
        let result = state.up("current");
        assert_eq!(result, Some("second"));
        let result = state.up("current");
        assert_eq!(result, Some("first"));
        let result = state.up("current");
        assert_eq!(result, None); // At top

        // 向下
        let result = state.down();
        assert_eq!(result, Some("second"));
        state.reset();
    }

    #[test]
    fn scheduled_tasks() {
        let mut state = ScheduledTasksState::new();
        state.add_task(ScheduledTaskEntry {
            id: "task1".to_string(),
            description: "Test task".to_string(),
            cron: "0 9 * * *".to_string(),
            enabled: true,
            last_run: None,
            next_run: None,
        });
        assert_eq!(state.tasks.len(), 1);
        state.toggle_selected();
        assert!(!state.tasks[0].enabled);
        state.remove_selected();
        assert_eq!(state.tasks.len(), 0);
    }
}
