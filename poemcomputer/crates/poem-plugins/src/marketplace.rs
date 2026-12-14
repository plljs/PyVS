use crate::PluginManifest;

/// 插件分类。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PluginCategory {
    /// 工具类。
    Tools,
    /// 主题类。
    Themes,
    /// 语言支持。
    Language,
    /// 集成类。
    Integration,
    /// 开发工具。
    DevTools,
    /// 其他。
    Other,
}

impl PluginCategory {
    /// 分类名称。
    pub fn name(&self) -> &'static str {
        match self {
            PluginCategory::Tools => "tools",
            PluginCategory::Themes => "themes",
            PluginCategory::Language => "language",
            PluginCategory::Integration => "integration",
            PluginCategory::DevTools => "devtools",
            PluginCategory::Other => "other",
        }
    }
}

/// 市场条目。
///
/// 条目包含 manifest、分类、下载量和评分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceEntry {
    /// 插件 manifest。
    pub manifest: PluginManifest,
    /// 展示摘要。
    pub summary: String,
    /// 分类。
    pub category: PluginCategory,
    /// 下载量。
    pub downloads: u64,
    /// 评分 (0-500, 表示 0.00-5.00)。
    pub rating: u32,
    /// 是否推荐。
    pub featured: bool,
    /// 版本历史。
    pub version_history: Vec<VersionEntry>,
}

/// 版本记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEntry {
    /// 版本号。
    pub version: String,
    /// 发布时间（毫秒时间戳）。
    pub released_at_ms: u64,
    /// 变更说明。
    pub changelog: String,
}

/// 排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    /// 按名称。
    Name,
    /// 按下载量。
    Downloads,
    /// 按评分。
    Rating,
    /// 按发布时间。
    Recent,
}

/// 插件市场。
///
/// 市场在内存中保存插件条目，并提供搜索、分类和排序。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marketplace {
    /// 条目列表。
    pub entries: Vec<MarketplaceEntry>,
}

/// Marketplace 来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceSource {
    /// Git 仓库。
    Git {
        url: String,
        reference: Option<String>,
    },
    /// GitHub owner/repo 简写。
    GitHub {
        repo: String,
        reference: Option<String>,
    },
    /// URL marketplace.json。
    Url { url: String },
    /// 本地 JSON 文件。
    File { path: String },
    /// 本地目录。
    Directory { path: String },
}

/// 解析 marketplace 输入，覆盖旧 TS 的 SSH、HTTP(S)、GitHub shorthand 和本地路径判定。
pub fn parse_marketplace_input(input: &str) -> Option<MarketplaceSource> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((url, reference)) = split_ref(trimmed)
        && is_ssh_git_url(url)
    {
        return Some(MarketplaceSource::Git {
            url: url.to_string(),
            reference,
        });
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let (url, reference) = split_ref(trimmed).unwrap_or((trimmed, None));
        if url.ends_with(".git") || url.contains("/_git/") || is_github_http_repo(url) {
            let git_url = if is_github_http_repo(url) && !url.ends_with(".git") {
                format!("{url}.git")
            } else {
                url.to_string()
            };
            return Some(MarketplaceSource::Git {
                url: git_url,
                reference,
            });
        }
        return Some(MarketplaceSource::Url {
            url: url.to_string(),
        });
    }

    if looks_like_local_path(trimmed) {
        if trimmed.ends_with(".json") {
            return Some(MarketplaceSource::File {
                path: trimmed.to_string(),
            });
        }
        return Some(MarketplaceSource::Directory {
            path: trimmed.to_string(),
        });
    }

    if trimmed.contains('/') && !trimmed.starts_with('@') && !trimmed.contains(':') {
        let (repo, reference) = split_ref_or_at(trimmed);
        return Some(MarketplaceSource::GitHub {
            repo: repo.to_string(),
            reference,
        });
    }

    None
}

fn split_ref(input: &str) -> Option<(&str, Option<String>)> {
    let mut parts = input.splitn(2, '#');
    let url = parts.next()?;
    let reference = parts.next().map(ToOwned::to_owned);
    Some((url, reference))
}

fn split_ref_or_at(input: &str) -> (&str, Option<String>) {
    if let Some((repo, reference)) = input.split_once('#') {
        return (repo, Some(reference.to_string()));
    }
    if let Some((repo, reference)) = input.rsplit_once('@')
        && repo.contains('/')
    {
        return (repo, Some(reference.to_string()));
    }
    (input, None)
}

fn is_ssh_git_url(input: &str) -> bool {
    let Some((user, rest)) = input.split_once('@') else {
        return false;
    };
    !user.is_empty()
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && rest.contains(':')
}

fn is_github_http_repo(input: &str) -> bool {
    let Some(rest) = input
        .strip_prefix("https://github.com/")
        .or_else(|| input.strip_prefix("http://github.com/"))
        .or_else(|| input.strip_prefix("https://www.github.com/"))
        .or_else(|| input.strip_prefix("http://www.github.com/"))
    else {
        return false;
    };
    let parts: Vec<&str> = rest.trim_end_matches(".git").split('/').collect();
    parts.len() >= 2 && !parts[0].is_empty() && !parts[1].is_empty()
}

fn looks_like_local_path(input: &str) -> bool {
    input.starts_with("./")
        || input.starts_with("../")
        || input.starts_with('/')
        || input.starts_with("~/")
        || input.starts_with(".\\")
        || input.starts_with("..\\")
        || (input.len() > 2
            && input.as_bytes()[1] == b':'
            && matches!(input.as_bytes()[2], b'/' | b'\\'))
}

impl Marketplace {
    /// 创建空市场。
    pub fn new() -> Self {
        Self::default()
    }

    /// 添加条目。
    pub fn add_entry(&mut self, entry: MarketplaceEntry) {
        self.entries.push(entry);
    }

    /// 搜索市场。
    ///
    /// `query` 是关键词；返回值按 ID 升序排列。
    pub fn search(&self, query: &str) -> Vec<&MarketplaceEntry> {
        let query = query.to_lowercase();
        let mut entries: Vec<&MarketplaceEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                entry.manifest.id.to_lowercase().contains(&query)
                    || entry.summary.to_lowercase().contains(&query)
                    || entry.manifest.description.to_lowercase().contains(&query)
                    || entry
                        .manifest
                        .tags
                        .iter()
                        .any(|t| t.to_lowercase().contains(&query))
            })
            .collect();
        entries.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        entries
    }

    /// 按分类筛选。
    pub fn by_category(&self, category: &PluginCategory) -> Vec<&MarketplaceEntry> {
        self.entries
            .iter()
            .filter(|e| &e.category == category)
            .collect()
    }

    /// 获取推荐插件。
    pub fn featured(&self) -> Vec<&MarketplaceEntry> {
        self.entries.iter().filter(|e| e.featured).collect()
    }

    /// 按指定方式排序后返回所有条目。
    pub fn sorted(&self, sort_by: SortBy) -> Vec<&MarketplaceEntry> {
        let mut entries: Vec<&MarketplaceEntry> = self.entries.iter().collect();
        match sort_by {
            SortBy::Name => entries.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id)),
            SortBy::Downloads => entries.sort_by(|a, b| {
                b.downloads
                    .cmp(&a.downloads)
                    .then_with(|| a.manifest.id.cmp(&b.manifest.id))
            }),
            SortBy::Rating => entries.sort_by(|a, b| {
                b.rating
                    .cmp(&a.rating)
                    .then_with(|| a.manifest.id.cmp(&b.manifest.id))
            }),
            SortBy::Recent => {
                entries.sort_by(|a, b| {
                    let a_latest = a
                        .version_history
                        .last()
                        .map(|v| v.released_at_ms)
                        .unwrap_or(0);
                    let b_latest = b
                        .version_history
                        .last()
                        .map(|v| v.released_at_ms)
                        .unwrap_or(0);
                    b_latest
                        .cmp(&a_latest)
                        .then_with(|| a.manifest.id.cmp(&b.manifest.id))
                });
            }
        }
        entries
    }

    /// 获取指定插件的最新版本。
    pub fn latest_version(&self, id: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.manifest.id == id)
            .and_then(|e| e.version_history.last().map(|v| v.version.as_str()))
    }

    /// 条目总数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按标签筛选。
    pub fn by_tag(&self, tag: &str) -> Vec<&MarketplaceEntry> {
        self.entries
            .iter()
            .filter(|e| e.manifest.has_tag(tag))
            .collect()
    }
}

#[cfg(test)]
mod parse_tests {
    use super::*;

    fn entry(id: &str, downloads: u64, rating: u32, released_at_ms: u64) -> MarketplaceEntry {
        MarketplaceEntry {
            manifest: PluginManifest::new(id, "1.0.0", "index.js", Vec::new()).unwrap(),
            summary: String::new(),
            category: PluginCategory::Other,
            downloads,
            rating,
            featured: false,
            version_history: vec![VersionEntry {
                version: "1.0.0".to_string(),
                released_at_ms,
                changelog: String::new(),
            }],
        }
    }

    #[test]
    fn parse_marketplace_git_sources() {
        assert_eq!(
            parse_marketplace_input("git@github.com:owner/repo.git#main"),
            Some(MarketplaceSource::Git {
                url: "git@github.com:owner/repo.git".to_string(),
                reference: Some("main".to_string())
            })
        );
        assert_eq!(
            parse_marketplace_input("https://github.com/owner/repo"),
            Some(MarketplaceSource::Git {
                url: "https://github.com/owner/repo.git".to_string(),
                reference: None
            })
        );
    }

    #[test]
    fn parse_marketplace_local_and_shorthand() {
        assert_eq!(
            parse_marketplace_input("./marketplace.json"),
            Some(MarketplaceSource::File {
                path: "./marketplace.json".to_string()
            })
        );
        assert_eq!(
            parse_marketplace_input("owner/repo@v1"),
            Some(MarketplaceSource::GitHub {
                repo: "owner/repo".to_string(),
                reference: Some("v1".to_string())
            })
        );
    }

    #[test]
    fn marketplace_sort_ties_are_stable_by_plugin_id() {
        let mut marketplace = Marketplace::new();
        marketplace.add_entry(entry("z-plugin", 10, 500, 100));
        marketplace.add_entry(entry("a-plugin", 10, 500, 100));
        marketplace.add_entry(entry("m-plugin", 20, 400, 50));

        assert_eq!(
            marketplace
                .sorted(SortBy::Downloads)
                .iter()
                .map(|entry| entry.manifest.id.as_str())
                .collect::<Vec<_>>(),
            vec!["m-plugin", "a-plugin", "z-plugin"]
        );
        assert_eq!(
            marketplace
                .sorted(SortBy::Rating)
                .iter()
                .map(|entry| entry.manifest.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a-plugin", "z-plugin", "m-plugin"]
        );
        assert_eq!(
            marketplace
                .sorted(SortBy::Recent)
                .iter()
                .map(|entry| entry.manifest.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a-plugin", "z-plugin", "m-plugin"]
        );
    }
}
