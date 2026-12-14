/// Slash 命令。
///
/// 命令包含名称、参数和原始文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    /// 命令名称，不含 `/`。
    pub name: String,
    /// 命令参数。
    pub args: Vec<String>,
    /// 原版 TS `parseSlashCommand` 返回的参数字符串。
    ///
    /// 保留命令名后的原始空格形态，供 MCP/插件命令或需要精确参数文本的调用方使用。
    pub args_raw: String,
    /// 是否是原版 `/tool (MCP) ...` 形态的 MCP slash 命令。
    pub is_mcp: bool,
    /// 原始输入。
    pub raw: String,
}
