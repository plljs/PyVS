//! 权限Profile增强功能。
//!
//! 基于Codex policy_transforms模式：
//! - Profile合并
//! - Profile交集
//! - Profile规范化
//! - 路径规范化
//!
//! 文件名称：profile_transforms.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::decision::PermissionEffect;
use crate::rule::PermissionRule;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 文件系统沙箱策略。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileSystemSandboxPolicy {
    /// 允许读取的路径。
    pub allow_read: Vec<String>,
    /// 拒绝读取的路径。
    pub deny_read: Vec<String>,
    /// 允许写入的路径。
    pub allow_write: Vec<String>,
    /// 拒绝写入的路径。
    pub deny_write: Vec<String>,
    /// 允许执行的路径。
    pub allow_exec: Vec<String>,
    /// 拒绝执行的路径。
    pub deny_exec: Vec<String>,
}

impl FileSystemSandboxPolicy {
    /// 创建空策略。
    pub fn empty() -> Self {
        Self {
            allow_read: Vec::new(),
            deny_read: Vec::new(),
            allow_write: Vec::new(),
            deny_write: Vec::new(),
            allow_exec: Vec::new(),
            deny_exec: Vec::new(),
        }
    }

    /// 创建完全开放策略。
    pub fn full_access() -> Self {
        Self {
            allow_read: vec!["*".to_string()],
            deny_read: Vec::new(),
            allow_write: vec!["*".to_string()],
            deny_write: Vec::new(),
            allow_exec: vec!["*".to_string()],
            deny_exec: Vec::new(),
        }
    }

    /// 添加允许读取路径。
    pub fn allow_read(mut self, path: impl Into<String>) -> Self {
        self.allow_read.push(path.into());
        self
    }

    /// 添加拒绝读取路径。
    pub fn deny_read(mut self, path: impl Into<String>) -> Self {
        self.deny_read.push(path.into());
        self
    }

    /// 添加允许写入路径。
    pub fn allow_write(mut self, path: impl Into<String>) -> Self {
        self.allow_write.push(path.into());
        self
    }

    /// 添加拒绝写入路径。
    pub fn deny_write(mut self, path: impl Into<String>) -> Self {
        self.deny_write.push(path.into());
        self
    }
}

/// 网络沙箱策略。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSandboxPolicy {
    /// 允许的域名。
    pub allowed_domains: Vec<String>,
    /// 拒绝的域名。
    pub denied_domains: Vec<String>,
    /// 允许的端口。
    pub allowed_ports: Vec<u16>,
    /// 拒绝的端口。
    pub denied_ports: Vec<u16>,
}

impl NetworkSandboxPolicy {
    /// 创建空策略。
    pub fn empty() -> Self {
        Self {
            allowed_domains: Vec::new(),
            denied_domains: Vec::new(),
            allowed_ports: Vec::new(),
            denied_ports: Vec::new(),
        }
    }

    /// 创建完全开放策略。
    pub fn full_access() -> Self {
        Self {
            allowed_domains: vec!["*".to_string()],
            denied_domains: Vec::new(),
            allowed_ports: Vec::new(),
            denied_ports: Vec::new(),
        }
    }
}

/// 附加权限Profile。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdditionalPermissionProfile {
    /// 文件系统策略。
    pub filesystem: FileSystemSandboxPolicy,
    /// 网络策略。
    pub network: NetworkSandboxPolicy,
    /// 最大glob扫描深度。
    pub glob_scan_max_depth: usize,
}

impl Default for AdditionalPermissionProfile {
    fn default() -> Self {
        Self {
            filesystem: FileSystemSandboxPolicy::empty(),
            network: NetworkSandboxPolicy::empty(),
            glob_scan_max_depth: 3,
        }
    }
}

impl AdditionalPermissionProfile {
    /// 创建空Profile。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 从权限规则构建。
    pub fn from_rules(rules: &[PermissionRule]) -> Self {
        let mut profile = Self::empty();

        for rule in rules {
            // 根据操作名称分类处理
            let op_name = rule.operation.as_str();
            match op_name {
                "read" | "Read" => {
                    // 从target获取路径
                    if let crate::rule::RuleTarget::PathPrefix(path) = &rule.target {
                        match rule.effect {
                            PermissionEffect::Allow => {
                                profile.filesystem.allow_read.push(path.clone())
                            }
                            PermissionEffect::Deny => {
                                profile.filesystem.deny_read.push(path.clone())
                            }
                            _ => {}
                        }
                    }
                }
                "write" | "Write" => {
                    if let crate::rule::RuleTarget::PathPrefix(path) = &rule.target {
                        match rule.effect {
                            PermissionEffect::Allow => {
                                profile.filesystem.allow_write.push(path.clone())
                            }
                            PermissionEffect::Deny => {
                                profile.filesystem.deny_write.push(path.clone())
                            }
                            _ => {}
                        }
                    }
                }
                "exec" | "Execute" | "bash" => {
                    if let crate::rule::RuleTarget::GlobPattern(cmd) = &rule.target {
                        match rule.effect {
                            PermissionEffect::Allow => {
                                profile.filesystem.allow_exec.push(cmd.clone())
                            }
                            PermissionEffect::Deny => {
                                profile.filesystem.deny_exec.push(cmd.clone())
                            }
                            _ => {}
                        }
                    }
                }
                "network" | "Network" => {
                    if let crate::rule::RuleTarget::GlobPattern(domain) = &rule.target {
                        match rule.effect {
                            PermissionEffect::Allow => {
                                profile.network.allowed_domains.push(domain.clone())
                            }
                            PermissionEffect::Deny => {
                                profile.network.denied_domains.push(domain.clone())
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }

        profile
    }
}

/// 规范化路径。
///
/// - 转换为绝对路径
/// - 处理相对路径
/// - 去除冗余分隔符
pub fn normalize_path(path: &str, cwd: &Path) -> String {
    if path.starts_with('/') {
        return path.replace('\\', "/");
    }
    let path = Path::new(path);

    // 如果已经是绝对路径，直接使用
    if path.is_absolute() {
        return path
            .canonicalize()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string_lossy().to_string());
    }

    // 相对路径：基于cwd解析
    cwd.join(path)
        .canonicalize()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| cwd.join(path).to_string_lossy().to_string())
}

fn granted_path_covers_request(granted: &str, requested: &str) -> bool {
    if granted == "*" {
        return true;
    }
    let normalize = |path: &str| {
        let normalized = path.replace('\\', "/");
        let normalized = normalized.trim_end_matches('/').to_string();
        #[cfg(windows)]
        let normalized = normalized.to_ascii_lowercase();
        normalized
    };
    let granted = normalize(granted);
    let requested = normalize(requested);
    requested == granted
        || requested
            .strip_prefix(&granted)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

/// 规范化Profile。
///
/// - 规范化所有路径
/// - 去除重复
/// - 排序路径列表
pub fn normalize_permission_profile(
    profile: AdditionalPermissionProfile,
    cwd: &Path,
) -> AdditionalPermissionProfile {
    let mut normalized = AdditionalPermissionProfile::empty();

    // 规范化文件系统路径
    normalized.filesystem.allow_read = profile
        .filesystem
        .allow_read
        .iter()
        .map(|p| normalize_path(p, cwd))
        .collect();

    normalized.filesystem.deny_read = profile
        .filesystem
        .deny_read
        .iter()
        .map(|p| normalize_path(p, cwd))
        .collect();

    normalized.filesystem.allow_write = profile
        .filesystem
        .allow_write
        .iter()
        .map(|p| normalize_path(p, cwd))
        .collect();

    normalized.filesystem.deny_write = profile
        .filesystem
        .deny_write
        .iter()
        .map(|p| normalize_path(p, cwd))
        .collect();

    // 规范化网络域名
    normalized.network.allowed_domains = profile
        .network
        .allowed_domains
        .iter()
        .map(|d| d.to_lowercase())
        .collect();

    normalized.network.denied_domains = profile
        .network
        .denied_domains
        .iter()
        .map(|d| d.to_lowercase())
        .collect();

    // 去除重复并排序
    normalized.filesystem.allow_read.sort();
    normalized.filesystem.allow_read.dedup();

    normalized.filesystem.deny_read.sort();
    normalized.filesystem.deny_read.dedup();

    normalized.filesystem.allow_write.sort();
    normalized.filesystem.allow_write.dedup();

    normalized.filesystem.deny_write.sort();
    normalized.filesystem.deny_write.dedup();

    normalized.network.allowed_domains.sort();
    normalized.network.allowed_domains.dedup();

    normalized.network.denied_domains.sort();
    normalized.network.denied_domains.dedup();

    normalized.glob_scan_max_depth = profile.glob_scan_max_depth;

    normalized
}

/// 合并权限Profile。
///
/// 合并两个Profile，优先级：deny > allow。
pub fn merge_permission_profiles(
    base: Option<&AdditionalPermissionProfile>,
    override_profile: Option<&AdditionalPermissionProfile>,
) -> AdditionalPermissionProfile {
    let base = base.cloned().unwrap_or_default();
    let override_vals = override_profile.cloned().unwrap_or_default();

    let mut merged = AdditionalPermissionProfile::empty();

    // 合并文件系统策略
    // 允许：合并两个列表
    merged.filesystem.allow_read = base.filesystem.allow_read.clone();
    merged
        .filesystem
        .allow_read
        .extend(override_vals.filesystem.allow_read);

    merged.filesystem.allow_write = base.filesystem.allow_write.clone();
    merged
        .filesystem
        .allow_write
        .extend(override_vals.filesystem.allow_write);

    merged.filesystem.allow_exec = base.filesystem.allow_exec.clone();
    merged
        .filesystem
        .allow_exec
        .extend(override_vals.filesystem.allow_exec);

    // 拒绝：合并两个列表（优先级最高）
    merged.filesystem.deny_read = base.filesystem.deny_read.clone();
    merged
        .filesystem
        .deny_read
        .extend(override_vals.filesystem.deny_read);

    merged.filesystem.deny_write = base.filesystem.deny_write.clone();
    merged
        .filesystem
        .deny_write
        .extend(override_vals.filesystem.deny_write);

    merged.filesystem.deny_exec = base.filesystem.deny_exec.clone();
    merged
        .filesystem
        .deny_exec
        .extend(override_vals.filesystem.deny_exec);

    // 合并网络策略
    merged.network.allowed_domains = base.network.allowed_domains.clone();
    merged
        .network
        .allowed_domains
        .extend(override_vals.network.allowed_domains);

    merged.network.denied_domains = base.network.denied_domains.clone();
    merged
        .network
        .denied_domains
        .extend(override_vals.network.denied_domains);

    merged.network.allowed_ports = base.network.allowed_ports.clone();
    merged
        .network
        .allowed_ports
        .extend(override_vals.network.allowed_ports);

    merged.network.denied_ports = base.network.denied_ports.clone();
    merged
        .network
        .denied_ports
        .extend(override_vals.network.denied_ports);

    // 使用较大的glob深度
    merged.glob_scan_max_depth = base
        .glob_scan_max_depth
        .max(override_vals.glob_scan_max_depth);

    merged
}

/// 计算权限Profile交集。
///
/// 计算请求权限与授予权限的交集。
pub fn intersect_permission_profiles(
    requested: AdditionalPermissionProfile,
    granted: AdditionalPermissionProfile,
    cwd: &Path,
) -> AdditionalPermissionProfile {
    let mut intersection = AdditionalPermissionProfile::empty();
    let wildcard = "*".to_string();

    // 允许读取：必须同时存在于请求和授予中
    intersection.filesystem.allow_read = requested
        .filesystem
        .allow_read
        .iter()
        .filter(|requested_path| {
            granted
                .filesystem
                .allow_read
                .iter()
                .any(|granted_path| granted_path_covers_request(granted_path, requested_path))
        })
        .cloned()
        .collect();

    // 允许写入：必须同时存在于请求和授予中
    intersection.filesystem.allow_write = requested
        .filesystem
        .allow_write
        .iter()
        .filter(|requested_path| {
            granted
                .filesystem
                .allow_write
                .iter()
                .any(|granted_path| granted_path_covers_request(granted_path, requested_path))
        })
        .cloned()
        .collect();

    // 拒绝：授予的拒绝列表优先
    intersection.filesystem.deny_read = granted.filesystem.deny_read.clone();
    intersection.filesystem.deny_write = granted.filesystem.deny_write.clone();

    // 网络域名：交集
    intersection.network.allowed_domains = requested
        .network
        .allowed_domains
        .iter()
        .filter(|d| {
            granted.network.allowed_domains.contains(d)
                || granted.network.allowed_domains.contains(&wildcard)
        })
        .cloned()
        .collect();

    intersection.network.denied_domains = granted.network.denied_domains.clone();

    intersection.glob_scan_max_depth = requested
        .glob_scan_max_depth
        .min(granted.glob_scan_max_depth);

    normalize_permission_profile(intersection, cwd)
}

/// 检查路径是否匹配拒绝规则。
pub struct ReadDenyMatcher {
    /// 拒绝规则列表。
    deny_patterns: Vec<String>,
}

impl ReadDenyMatcher {
    /// 创建新的匹配器。
    pub fn new(deny_patterns: Vec<String>) -> Self {
        Self { deny_patterns }
    }

    /// 检查路径是否被拒绝。
    pub fn is_denied(&self, path: &Path) -> bool {
        let path_str = path.to_string_lossy();

        for pattern in &self.deny_patterns {
            if pattern == "*" {
                return true;
            }

            // 精确匹配
            if path_str.as_ref() == pattern.as_str() {
                return true;
            }

            // glob匹配
            if glob_match(pattern, &path_str) {
                return true;
            }
        }

        false
    }
}

/// 简单的glob匹配。
fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }

    if pattern.ends_with("/*") {
        let prefix = &pattern[..pattern.len() - 2];
        return text.starts_with(prefix);
    }

    if pattern.starts_with("*.") {
        let suffix = &pattern[1..];
        return text.ends_with(suffix);
    }

    pattern == text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_normalize_path() {
        let cwd = PathBuf::from("/home/user");
        let normalized = normalize_path("test.txt", &cwd);
        assert!(normalized.contains("test.txt"));
    }

    #[test]
    fn test_merge_profiles() {
        let base = AdditionalPermissionProfile {
            filesystem: FileSystemSandboxPolicy {
                allow_read: vec!["/home".to_string()],
                deny_read: vec!["/etc/passwd".to_string()],
                allow_write: vec!["/tmp".to_string()],
                deny_write: vec!["/etc".to_string()],
                allow_exec: vec!["*".to_string()],
                deny_exec: vec!["rm".to_string()],
            },
            network: NetworkSandboxPolicy::empty(),
            glob_scan_max_depth: 3,
        };

        let merged = merge_permission_profiles(Some(&base), None);
        assert!(
            merged
                .filesystem
                .allow_read
                .iter()
                .any(|path| path == "/home")
        );
        assert!(
            merged
                .filesystem
                .deny_read
                .iter()
                .any(|path| path == "/etc/passwd")
        );
    }

    #[test]
    fn test_intersect_profiles() {
        let requested = AdditionalPermissionProfile {
            filesystem: FileSystemSandboxPolicy {
                allow_write: vec!["/tmp/test".to_string()],
                deny_write: vec!["/etc".to_string()],
                ..FileSystemSandboxPolicy::empty()
            },
            network: NetworkSandboxPolicy::empty(),
            glob_scan_max_depth: 5,
        };

        let granted = AdditionalPermissionProfile {
            filesystem: FileSystemSandboxPolicy {
                allow_write: vec!["/tmp".to_string()],
                deny_write: vec!["/tmp/secret".to_string()],
                ..FileSystemSandboxPolicy::empty()
            },
            network: NetworkSandboxPolicy::empty(),
            glob_scan_max_depth: 3,
        };

        let cwd = PathBuf::from("/");
        let intersection = intersect_permission_profiles(requested, granted, &cwd);

        // /tmp/test 应该被允许（因为 granted 允许 /tmp）
        assert!(
            intersection
                .filesystem
                .allow_write
                .iter()
                .any(|path| path == "/tmp/test")
        );
        // 拒绝应该保留授予的拒绝列表
        assert!(
            intersection
                .filesystem
                .deny_write
                .iter()
                .any(|path| path == "/tmp/secret")
        );
        // glob深度应该取最小值
        assert_eq!(intersection.glob_scan_max_depth, 3);
    }

    #[test]
    fn test_read_deny_matcher() {
        let matcher = ReadDenyMatcher::new(vec!["/etc/*".to_string(), "*.secret".to_string()]);

        assert!(matcher.is_denied(&PathBuf::from("/etc/passwd")));
        assert!(matcher.is_denied(&PathBuf::from("/home/user/data.secret")));
        assert!(!matcher.is_denied(&PathBuf::from("/home/user/data.txt")));
    }
}
