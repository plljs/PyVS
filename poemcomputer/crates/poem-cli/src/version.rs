//! 版本和产品信息。
//!
//! 集中管理软件的版本号、作者、版权、产品名称等元数据。

/// 产品名称。
pub const PRODUCT_NAME: &str = "PoemAI";

/// 版本号（从 Cargo.toml 自动获取）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 作者。
pub const AUTHORS: &str = env!("CARGO_PKG_AUTHORS");

/// 许可证。
pub const LICENSE: &str = env!("CARGO_PKG_LICENSE");

/// 版权信息。
pub const COPYRIGHT: &str = "Copyright (c) 2024-2025 JensenLi. All rights reserved.";

/// 仓库地址。
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// 产品描述。
pub const DESCRIPTION: &str = env!("CARGO_PKG_DESCRIPTION");

/// 返回完整版本字符串。
///
/// 格式：`PoemAI v0.1.0`
pub fn full_version() -> String {
    format!("{} v{}", PRODUCT_NAME, VERSION)
}

/// 返回详细版本字符串。
///
/// 格式：`PoemAI v0.1.0 (AI-powered command line interface)`
pub fn detailed_version() -> String {
    format!("{} v{} ({})", PRODUCT_NAME, VERSION, DESCRIPTION)
}

/// 返回版权和许可证信息。
pub fn legal_info() -> String {
    format!(
        "{}\nAuthor: {}\nLicense: {}\nRepository: {}",
        COPYRIGHT, AUTHORS, LICENSE, REPOSITORY
    )
}

/// 返回完整的版本信息（用于 --version）。
pub fn version_banner() -> String {
    format!(
        "{} v{}\n{}\nAuthor: {}\nLicense: {}",
        PRODUCT_NAME, VERSION, COPYRIGHT, AUTHORS, LICENSE
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_full_version() {
        let v = full_version();
        assert!(v.contains("PoemAI"));
        assert!(v.contains("v"));
    }

    #[test]
    fn test_legal_info() {
        let info = legal_info();
        assert!(info.contains("JensenLi"));
        assert!(info.contains("MIT"));
    }

    #[test]
    fn test_version_banner() {
        let banner = version_banner();
        assert!(banner.contains("PoemAI"));
        assert!(banner.contains("JensenLi"));
        assert!(banner.contains("Copyright"));
    }
}
