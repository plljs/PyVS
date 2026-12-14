//! macOS Seatbelt 沙箱配置文件生成器。
//!
//! 本模块提供生成 Seatbelt (sandbox-exec) 配置文件的工具，
//! 可对文件系统、网络和进程权限进行细粒度控制。

use std::path::PathBuf;

/// Seatbelt 配置文件版本。
const PROFILE_VERSION: &str = "1";

/// 用于 macOS sandbox-exec 的 Seatbelt 配置文件构建器。
#[derive(Debug, Clone)]
pub struct SeatbeltProfileBuilder {
    /// 允许的读取路径。
    read_paths: Vec<PathBuf>,
    /// 允许的写入路径。
    write_paths: Vec<PathBuf>,
    /// 允许的可执行路径。
    exec_paths: Vec<PathBuf>,
    /// 即使在写入允许范围内也必须拒绝写入的路径（子路径匹配）。
    protected_write_paths: Vec<PathBuf>,
    /// 允许的网络域名。
    network_domains: Vec<String>,
    /// 是否允许网络。
    allow_network: bool,
    /// 是否允许 mach 查找 (IPC)。
    allow_mach: bool,
    /// 是否允许发送信号。
    allow_signal: bool,
    /// 自定义规则。
    custom_rules: Vec<String>,
}

impl SeatbeltProfileBuilder {
    /// 创建新的 Seatbelt 配置文件构建器。
    pub fn new() -> Self {
        Self {
            read_paths: Vec::new(),
            write_paths: Vec::new(),
            exec_paths: Vec::new(),
            protected_write_paths: Vec::new(),
            network_domains: Vec::new(),
            allow_network: false,
            allow_mach: false,
            allow_signal: false,
            custom_rules: Vec::new(),
        }
    }

    /// 创建只读配置文件构建器。
    pub fn read_only(paths: Vec<PathBuf>) -> Self {
        let mut builder = Self::new();
        builder.read_paths = paths;
        builder
    }

    /// 创建具有写入权限的工作区配置文件构建器。
    pub fn workspace(work_paths: Vec<PathBuf>, network: bool) -> Self {
        let mut builder = Self::new();
        builder.read_paths = work_paths.clone();
        builder.write_paths = work_paths;
        builder.allow_network = network;
        builder
    }

    /// 创建无限制的配置文件构建器（危险）。
    pub fn unrestricted() -> Self {
        let mut builder = Self::new();
        builder.allow_network = true;
        builder.allow_mach = true;
        builder.allow_signal = true;
        builder
    }

    /// 添加读取路径。
    pub fn allow_read(mut self, path: impl Into<PathBuf>) -> Self {
        self.read_paths.push(path.into());
        self
    }

    /// 添加写入路径。
    pub fn allow_write(mut self, path: impl Into<PathBuf>) -> Self {
        self.write_paths.push(path.into());
        self
    }

    /// 拒绝对路径（及其子路径）的写入。SBPL 为“最后匹配生效”，因此 deny 规则
    /// 在 `build` 中位于所有 `allow file-write*` 之后，能够覆盖写入允许。
    pub fn deny_write(mut self, path: impl Into<PathBuf>) -> Self {
        self.protected_write_paths.push(path.into());
        self
    }

    /// 添加可执行路径。
    pub fn allow_exec(mut self, path: impl Into<PathBuf>) -> Self {
        self.exec_paths.push(path.into());
        self
    }

    /// 添加网络域名。
    pub fn allow_domain(mut self, domain: impl Into<String>) -> Self {
        self.network_domains.push(domain.into());
        self
    }

    /// 启用或禁用网络访问。
    pub fn with_network(mut self, allow: bool) -> Self {
        self.allow_network = allow;
        self
    }

    /// 启用或禁用 mach 查找 (IPC)。
    pub fn with_mach(mut self, allow: bool) -> Self {
        self.allow_mach = allow;
        self
    }

    /// 启用或禁用信号发送。
    pub fn with_signal(mut self, allow: bool) -> Self {
        self.allow_signal = allow;
        self
    }

    /// 添加自定义规则。
    pub fn custom_rule(mut self, rule: impl Into<String>) -> Self {
        self.custom_rules.push(rule.into());
        self
    }

    /// 构建 Seatbelt 配置文件字符串。
    pub fn build(&self) -> String {
        let mut rules = Vec::new();

        // 版本头
        rules.push(format!("(version {})", PROFILE_VERSION));

        // 默认拒绝
        rules.push("(deny default)".to_string());

        // 调试日志（可选，用于故障排除）
        // rules.push("(debug all)".to_string());

        // 文件系统规则
        for path in &self.read_paths {
            let path_str = escape_profile_string(&path.to_string_lossy());
            rules.push(format!(r#"(allow file-read* (subpath "{}"))"#, path_str));
        }

        for path in &self.write_paths {
            let path_str = escape_profile_string(&path.to_string_lossy());
            rules.push(format!(r#"(allow file-write* (subpath "{}"))"#, path_str));
        }

        // 写入保护必须排在所有写入允许之后（SBPL 最后匹配生效）。
        for path in &self.protected_write_paths {
            let path_str = escape_profile_string(&path.to_string_lossy());
            rules.push(format!(r#"(deny file-write* (subpath "{}"))"#, path_str));
        }

        // 可执行文件规则
        for path in &self.exec_paths {
            let path_str = escape_profile_string(&path.to_string_lossy());
            rules.push(format!(r#"(allow process-exec (literal "{}"))"#, path_str));
        }

        // 允许执行系统二进制文件
        rules.push(r#"(allow process-exec (subpath "/usr/bin"))"#.to_string());
        rules.push(r#"(allow process-exec (subpath "/bin"))"#.to_string());
        rules.push(r#"(allow process-exec (subpath "/usr/local/bin"))"#.to_string());

        // 网络规则
        if self.allow_network {
            if self.network_domains.is_empty() {
                // 允许所有网络
                rules.push("(allow network*)".to_string());
            } else {
                // 允许特定域名
                for domain in &self.network_domains {
                    rules.push(format!(
                        r#"(allow network* (remote (literal "*:{}")))"#,
                        domain
                    ));
                }
            }
        } else {
            rules.push("(deny network*)".to_string());
        }

        // Mach (IPC) 规则
        if self.allow_mach {
            rules.push("(allow mach-lookup)".to_string());
        }

        // 信号规则
        if self.allow_signal {
            rules.push("(allow signal (target self))".to_string());
        }

        // 系统目录（始终允许读取以保证基本功能）
        rules.push(r#"(allow file-read* (subpath "/usr"))"#.to_string());
        rules.push(r#"(allow file-read* (subpath "/System"))"#.to_string());
        rules.push(r#"(allow file-read* (subpath "/Library"))"#.to_string());

        // 进程信息
        rules.push("(allow process-info-pidinfo)".to_string());
        rules.push("(allow process-info-setproctitle)".to_string());

        // 自定义规则
        for rule in &self.custom_rules {
            rules.push(rule.clone());
        }

        rules.join("\n")
    }
}

fn escape_profile_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

impl Default for SeatbeltProfileBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// 预定义的 Seatbelt 配置文件。
pub mod presets {
    use super::*;
    use std::path::PathBuf;

    /// 创建用于查看文件的只读配置文件。
    pub fn read_only(readable_roots: Vec<PathBuf>) -> String {
        SeatbeltProfileBuilder::read_only(readable_roots).build()
    }

    /// 创建用于在项目内编辑的工作区配置文件。
    pub fn workspace(workspace_root: PathBuf, network: bool) -> String {
        SeatbeltProfileBuilder::workspace(vec![workspace_root], network).build()
    }

    /// 创建具有更宽松设置的开发配置文件。
    pub fn development(workspace_root: PathBuf) -> String {
        SeatbeltProfileBuilder::workspace(vec![workspace_root.clone()], true)
            .allow_read(PathBuf::from("/usr/local"))
            .allow_read(PathBuf::from("/opt"))
            .with_mach(true)
            .build()
    }

    /// 创建用于运行测试的测试配置文件。
    pub fn testing(workspace_root: PathBuf) -> String {
        SeatbeltProfileBuilder::workspace(vec![workspace_root.clone()], true)
            .with_mach(true)
            .with_signal(true)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_only_profile() {
        let profile = SeatbeltProfileBuilder::read_only(vec![PathBuf::from("/workspace")]).build();

        assert!(profile.contains("(version 1)"));
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("file-read*"));
        assert!(profile.contains("/workspace"));
        assert!(!profile.contains("file-write*"));
    }

    #[test]
    fn test_workspace_profile() {
        let profile =
            SeatbeltProfileBuilder::workspace(vec![PathBuf::from("/workspace")], true).build();

        assert!(profile.contains("file-write*"));
        assert!(profile.contains("allow network*"));
    }

    #[test]
    fn test_network_domain_profile() {
        let profile = SeatbeltProfileBuilder::new()
            .allow_domain("api.example.com")
            .with_network(true)
            .build();

        assert!(profile.contains("api.example.com"));
    }

    #[test]
    fn test_custom_rule() {
        let profile = SeatbeltProfileBuilder::new()
            .custom_rule("(allow sysctl-read)")
            .build();

        assert!(profile.contains("sysctl-read"));
    }

    #[test]
    fn profile_does_not_grant_global_user_or_temp_access() {
        let profile = SeatbeltProfileBuilder::new().build();
        assert!(!profile.contains(r#"(subpath "/Users")"#));
        assert!(!profile.contains(r#"(subpath "/tmp")"#));
    }

    #[test]
    fn profile_denies_protected_write_after_write_allow() {
        let profile = SeatbeltProfileBuilder::workspace(vec![PathBuf::from("/work")], false)
            .deny_write(PathBuf::from("/work/.poem"))
            .build();
        let allow_pos = profile
            .find(r#"(allow file-write* (subpath "/work"))"#)
            .expect("write allow present");
        let deny_pos = profile
            .find(r#"(deny file-write* (subpath "/work/.poem"))"#)
            .expect("deny rule present");
        assert!(
            deny_pos > allow_pos,
            "deny must follow write allow (last match wins)"
        );
    }

    #[test]
    fn profile_escapes_untrusted_paths() {
        let profile = SeatbeltProfileBuilder::new()
            .allow_read(PathBuf::from("/tmp/a\"b"))
            .build();
        assert!(profile.contains("/tmp/a\\\"b"));
        assert!(!profile.contains("/tmp/a\"b\"))"));
    }
}
