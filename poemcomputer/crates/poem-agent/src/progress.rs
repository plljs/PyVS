//! Agent进度跟踪模块。
//!
//! 本模块移植TypeScript `tasks/LocalAgentTask/LocalAgentTask.tsx` 的非UI状态逻辑。
//!
//! 文件名称：progress.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::{Deserialize, Serialize};

// 这两个常量分别控制活动预览长度和内部结构化输出工具的过滤规则。

/// 最大最近活动记录数。
const MAX_RECENT_ACTIVITIES: usize = 5;

/// 合成输出工具名称。
const SYNTHETIC_OUTPUT_TOOL_NAME: &str = "StructuredOutput";

/// 工具活动记录。
///
/// 显示在Agent进度中的工具调用活动信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolActivity {
    /// 工具名称。
    pub tool_name: String,
    /// 可选的预渲染人类活动描述。
    pub activity_description: Option<String>,
    /// 是否为搜索操作。
    pub is_search: Option<bool>,
    /// 是否为读取操作。
    pub is_read: Option<bool>,
}

impl ToolActivity {
    /// 创建工具活动记录（不含分类元数据）。
    ///
    /// # 参数
    /// - `tool_name`: 工具名称
    ///
    /// # 返回值
    /// 新的ToolActivity实例
    pub fn new(tool_name: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            activity_description: None,
            is_search: None,
            is_read: None,
        }
    }

    /// 附加活动描述。
    ///
    /// # 参数
    /// - `description`: 人类可读的活动描述文本
    ///
    /// # 返回值
    /// 更新后的ToolActivity实例
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.activity_description = Some(description.into());
        self
    }

    /// 附加读取/搜索分类标记。
    ///
    /// # 参数
    /// - `is_search`: 是否为搜索操作
    /// - `is_read`: 是否为读取操作
    ///
    /// # 返回值
    /// 更新后的ToolActivity实例
    pub fn with_classification(mut self, is_search: bool, is_read: bool) -> Self {
        self.is_search = Some(is_search);
        self.is_read = Some(is_read);
        self
    }
}

/// Agent使用统计信息。
///
/// 来自assistant轮次的使用计数器。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentUsage {
    /// 当前请求的累积输入token数。
    pub input_tokens: u64,
    /// 每轮次的输出token数。
    pub output_tokens: u64,
    /// 缓存创建输入token数（如果报告）。
    pub cache_creation_input_tokens: Option<u64>,
    /// 缓存读取输入token数（如果报告）。
    pub cache_read_input_tokens: Option<u64>,
}

impl AgentUsage {
    /// 计算总输入token数。
    ///
    /// 包括基本输入token加上缓存相关的token。
    ///
    /// # 返回值
    /// 总输入token数
    fn total_input_tokens(self) -> u64 {
        self.input_tokens
            + self.cache_creation_input_tokens.unwrap_or(0)
            + self.cache_read_input_tokens.unwrap_or(0)
    }
}

/// Agent进度快照。
///
/// 包含工具调用计数、token统计和最近活动记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentProgress {
    /// assistant tool_use块的数量。
    pub tool_use_count: usize,
    /// 最新的累积输入token加输出token总数。
    pub token_count: u64,
    /// 最后一次非内部工具活动。
    pub last_activity: Option<ToolActivity>,
    /// 最近的非内部工具活动，最多保留5条。
    pub recent_activities: Vec<ToolActivity>,
    /// 可选的背景摘要文本。
    pub summary: Option<String>,
}

/// 可变的进度跟踪器。
///
/// TypeScript将 `input_tokens` 视为每轮次的累积值，而 `output_tokens` 是每轮次的增量值，
/// 因此input会被替换，而output会累加。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgressTracker {
    /// assistant tool_use块的数量。
    pub tool_use_count: usize,
    /// 最新的累积输入token数。
    pub latest_input_tokens: u64,
    /// 每轮次输出token数的总和。
    pub cumulative_output_tokens: u64,
    /// 最近的非内部工具活动，最多保留5条。
    pub recent_activities: Vec<ToolActivity>,
}

impl ProgressTracker {
    /// 创建空的进度跟踪器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回TypeScript兼容的总token计数。
    ///
    /// # 返回值
    /// 总token数 = 最新输入token + 累积输出token
    pub fn token_count(&self) -> u64 {
        self.latest_input_tokens + self.cumulative_output_tokens
    }

    /// 从assistant消息更新进度。
    ///
    /// 非assistant消息应由调用方跳过；此方法专门针对TypeScript使用的assistant轮次数据。
    ///
    /// # 参数
    /// - `usage`: Agent使用统计信息
    /// - `tool_uses`: 工具活动迭代器
    pub fn update_from_assistant_message(
        &mut self,
        usage: AgentUsage,
        tool_uses: impl IntoIterator<Item = ToolActivity>,
    ) {
        // 输入token按最新一轮覆盖，输出token按轮次累加，以匹配TS端语义。
        self.latest_input_tokens = usage.total_input_tokens();
        // 累加每轮次的输出token
        self.cumulative_output_tokens += usage.output_tokens;

        // 处理每个工具活动：内部工具计入调用总数，但不展示在活动预览中。
        for activity in tool_uses {
            self.tool_use_count += 1;
            // 排除内部工具（如StructuredOutput）
            if activity.tool_name != SYNTHETIC_OUTPUT_TOOL_NAME {
                self.recent_activities.push(activity);
            }
        }

        // 保留最近五条活动；从头部删除最旧记录。
        while self.recent_activities.len() > MAX_RECENT_ACTIVITIES {
            self.recent_activities.remove(0);
        }
    }

    /// 返回不可变的进度快照。
    ///
    /// # 返回值
    /// 包含当前进度状态的AgentProgress实例
    pub fn progress(&self) -> AgentProgress {
        AgentProgress {
            tool_use_count: self.tool_use_count,
            token_count: self.token_count(),
            last_activity: self.recent_activities.last().cloned(),
            recent_activities: self.recent_activities.clone(),
            summary: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_tracker_uses_latest_input_and_cumulative_output_tokens() {
        let mut tracker = ProgressTracker::new();

        tracker.update_from_assistant_message(
            AgentUsage {
                input_tokens: 100,
                output_tokens: 10,
                cache_creation_input_tokens: Some(5),
                cache_read_input_tokens: Some(7),
            },
            [ToolActivity::new("Read")],
        );
        tracker.update_from_assistant_message(
            AgentUsage {
                input_tokens: 250,
                output_tokens: 12,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: Some(3),
            },
            [ToolActivity::new("Bash")],
        );

        assert_eq!(tracker.latest_input_tokens, 253);
        assert_eq!(tracker.cumulative_output_tokens, 22);
        assert_eq!(tracker.token_count(), 275);
        assert_eq!(tracker.progress().token_count, 275);
    }

    #[test]
    fn progress_tracker_counts_internal_tool_but_omits_it_from_activity_preview() {
        let mut tracker = ProgressTracker::new();

        tracker.update_from_assistant_message(
            AgentUsage {
                input_tokens: 10,
                output_tokens: 2,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            },
            [
                ToolActivity::new("StructuredOutput"),
                ToolActivity::new("Grep").with_description("Searching src"),
            ],
        );

        let progress = tracker.progress();
        assert_eq!(progress.tool_use_count, 2);
        assert_eq!(progress.recent_activities.len(), 1);
        assert_eq!(progress.last_activity.unwrap().tool_name, "Grep");
    }

    #[test]
    fn progress_tracker_keeps_only_five_recent_activities() {
        let mut tracker = ProgressTracker::new();

        for i in 0..7 {
            tracker.update_from_assistant_message(
                AgentUsage {
                    input_tokens: i,
                    output_tokens: 1,
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                },
                [ToolActivity::new(format!("tool-{i}"))],
            );
        }

        let progress = tracker.progress();
        assert_eq!(progress.tool_use_count, 7);
        assert_eq!(progress.recent_activities.len(), 5);
        assert_eq!(progress.recent_activities[0].tool_name, "tool-2");
        assert_eq!(progress.last_activity.unwrap().tool_name, "tool-6");
    }
}
