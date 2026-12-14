use std::collections::BTreeMap;
use std::time::Duration;

/// Slash 动作。
///
/// 动作由 REPL 或 CLI 适配层消费。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashAction {
    /// 渲染文本。
    RenderText(String),
    /// 清空屏幕。
    Clear,
    /// 退出 REPL。
    Exit,
    /// 恢复会话。
    ResumeSession(String),
    /// 导入并恢复完整会话 Bundle。
    ImportSession(String),
    /// 分支当前对话。
    ///
    /// `Some` 表示用户通过 `/branch [name]` 或 `/fork [name]` 传入的标题基名。
    BranchConversation(Option<String>),
    /// 启动 fork-subagent。
    ///
    /// 值是 `/fork <directive>` 的指令文本。真实执行需要 TUI/query runtime 注入
    /// 父 assistant message、父系统提示、精确工具池和后台任务注册；未配置时上层必须
    /// fail-closed，不能退回旧 `/branch` 行为。
    ForkSubagent(String),
    /// 打开 agent 管理界面。
    ///
    /// TS `/agents` 打开交互式 AgentsMenu；上层没有完整交互菜单时也必须使用真实
    /// agent definitions 渲染，不能返回占位的空列表。
    OpenAgents,
    /// 重命名当前会话。
    ///
    /// 值是 `/rename [name]` 的手动名称；自动生成名称仍由上层迁移。
    RenameSession(String),
    /// 清除会话。
    ClearSession,
    /// 由宿主 CLI/TUI 运行已迁移的命令 renderer。
    ///
    /// slash registry 本身不持有完整 `CliContext`，因此这些命令只做解析和路由；
    /// 真实业务逻辑由宿主使用当前运行态执行，避免返回占位成功文本。
    RunHostCommand {
        /// 命令名。
        name: String,
        /// 命令参数。
        args: Vec<String>,
    },
    /// 导出会话。
    Export(Option<String>),
}

/// Slash 运行时。
///
/// 运行时保存命令执行依赖和安全边界。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashRuntime {
    /// 配置键值。
    pub config: BTreeMap<String, String>,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时。
    pub timeout: Duration,
    /// 是否允许写操作。
    pub allow_write: bool,
    /// 会话 ID。
    pub sessions: Vec<String>,
}

impl SlashRuntime {
    /// 创建快照运行时。
    ///
    /// 返回值不读取用户配置。
    #[cfg(test)]
    pub fn snapshot() -> Self {
        let mut config = BTreeMap::new();
        config.insert("model".to_string(), "poem-mock".to_string());
        config.insert("language".to_string(), "zh".to_string());
        Self {
            config,
            cancelled: false,
            timeout: Duration::from_secs(2),
            allow_write: true,
            sessions: vec!["session-001".to_string()],
        }
    }
}
