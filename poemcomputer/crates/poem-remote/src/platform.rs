/// 远程平台。
///
/// 平台用于记录 Windows、macOS、Linux 和 SSH 的路径差异。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePlatform {
    /// Windows 目标。
    Windows,
    /// macOS 目标。
    Macos,
    /// Linux 目标。
    Linux,
    /// SSH 跳板目标。
    Ssh,
}

/// 归一化远程目标。
///
/// `target` 是用户输入目标；`platform` 是远程平台。
/// 返回值用于连接摘要，不访问网络。
pub fn normalize_remote_target(target: &str, platform: RemotePlatform) -> String {
    let trimmed = target.trim();
    match platform {
        RemotePlatform::Windows => trimmed.replace('/', "\\"),
        RemotePlatform::Macos | RemotePlatform::Linux | RemotePlatform::Ssh => {
            trimmed.replace('\\', "/")
        }
    }
}
