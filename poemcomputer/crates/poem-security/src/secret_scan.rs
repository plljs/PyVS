//! Secret 扫描模块。
//!
//! 扫描代码/日志中的 API key、token 泄漏。

use crate::{RiskLevel, SecurityFinding};
use poem_i18n::{t, t_with_params};
use regex::Regex;
use std::sync::OnceLock;

/// Secret 模式定义。
struct SecretPattern {
    /// 模式名称。
    name: &'static str,
    /// 前缀匹配。
    prefix: &'static str,
    /// 风险级别。
    risk: RiskLevel,
}

/// 常见 secret 模式列表。
const SECRET_PATTERNS: &[SecretPattern] = &[
    SecretPattern {
        name: "OpenAI API Key",
        prefix: "sk-",
        risk: RiskLevel::Critical,
    },
    SecretPattern {
        name: "AWS Access Key",
        prefix: "AKIA",
        risk: RiskLevel::Critical,
    },
    SecretPattern {
        name: "GitHub Token",
        prefix: "ghp_",
        risk: RiskLevel::Critical,
    },
    SecretPattern {
        name: "Generic API Key",
        prefix: "api_key=",
        risk: RiskLevel::High,
    },
    SecretPattern {
        name: "Generic Token",
        prefix: "token=",
        risk: RiskLevel::High,
    },
    SecretPattern {
        name: "Password",
        prefix: "password=",
        risk: RiskLevel::High,
    },
    SecretPattern {
        name: "Secret",
        prefix: "secret=",
        risk: RiskLevel::High,
    },
    SecretPattern {
        name: "Bearer Token",
        prefix: "Bearer ",
        risk: RiskLevel::High,
    },
    SecretPattern {
        name: "Authorization",
        prefix: "Authorization:",
        risk: RiskLevel::Medium,
    },
    SecretPattern {
        name: "Private Key",
        prefix: "-----BEGIN",
        risk: RiskLevel::Critical,
    },
];

/// Secret 扫描器。
pub struct SecretScanner {
    /// 自定义模式。
    custom_patterns: Vec<SecretPattern>,
}

impl SecretScanner {
    /// 创建 secret 扫描器。
    pub fn new() -> Self {
        Self {
            custom_patterns: Vec::new(),
        }
    }

    /// 添加自定义模式。
    ///
    /// `name` 是模式名称；`prefix` 是前缀；`risk` 是风险级别。
    pub fn add_pattern(&mut self, name: &'static str, prefix: &'static str, risk: RiskLevel) {
        self.custom_patterns
            .push(SecretPattern { name, prefix, risk });
    }

    /// 扫描文本中的 secret。
    ///
    /// `text` 是待扫描文本；`scope` 是范围标识。
    pub fn scan(&self, text: &str, scope: &str) -> Vec<SecurityFinding> {
        let mut findings = Vec::new();
        let all_patterns: Vec<&SecretPattern> = SECRET_PATTERNS
            .iter()
            .chain(self.custom_patterns.iter())
            .collect();

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            for pattern in &all_patterns {
                let lower = trimmed.to_ascii_lowercase();
                if lower.contains(&pattern.prefix.to_ascii_lowercase()) {
                    findings.push(
                        SecurityFinding::new(
                            scope,
                            pattern.risk,
                            t_with_params(
                                "security.secret.foundSuspected",
                                &[("name", pattern.name)],
                            ),
                        )
                        .with_suggestion(t("security.secret.storageViaEnv")),
                    );
                }
            }
        }

        for matched in scan_curated_secrets(text) {
            findings.push(
                SecurityFinding::new(
                    scope,
                    RiskLevel::Critical,
                    t_with_params(
                        "security.secret.foundSuspected",
                        &[("name", &matched.label)],
                    ),
                )
                .with_suggestion(t("security.secret.removalSuggestion")),
            );
        }

        findings
    }
}

impl Default for SecretScanner {
    fn default() -> Self {
        Self::new()
    }
}

/// 脱敏 secret 值。
///
/// `text` 是包含 secret 的文本；返回值遮盖敏感部分。
pub fn mask_secret(text: &str) -> String {
    if text.len() <= 8 {
        return "*".repeat(text.len());
    }
    let visible = &text[..4];
    let masked = "*".repeat(text.len() - 4);
    format!("{}{}", visible, masked)
}

/// 检查文本是否包含 secret。
///
/// `text` 是待检查文本；返回是否包含 secret。
pub fn contains_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SECRET_PATTERNS
        .iter()
        .any(|p| lower.contains(&p.prefix.to_ascii_lowercase()))
        || !scan_curated_secrets(text).is_empty()
}

/// TS curated secret 规则的匹配结果。
///
/// 结果只保存规则 ID 和标签，不保存 secret 原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuratedSecretMatch {
    /// Gitleaks 风格规则 ID。
    pub rule_id: String,
    /// 用户可读标签。
    pub label: String,
}

/// TS team memory curated secret 扫描器。
///
/// 该扫描器迁移自 `services/teamMemorySync/secretScanner.ts` 的高置信规则表。
#[derive(Debug, Clone, Default)]
pub struct CuratedSecretScanner;

impl CuratedSecretScanner {
    /// 创建 curated secret 扫描器。
    pub fn new() -> Self {
        Self
    }

    /// 扫描文本中的 curated secret。
    ///
    /// `content` 是待扫描文本；返回值按规则去重，不包含 secret 原文。
    pub fn scan(&self, content: &str) -> Vec<CuratedSecretMatch> {
        scan_curated_secrets(content)
    }
}

/// 高置信 secret 规则。
struct CuratedSecretRule {
    /// Gitleaks 风格规则 ID。
    id: &'static str,
    /// Rust regex 源码。
    pattern: &'static str,
}

/// 扫描 TS curated secret。
pub fn scan_curated_secrets(content: &str) -> Vec<CuratedSecretMatch> {
    let rules = match compiled_curated_secret_rules() {
        Ok(rules) => rules,
        Err(error) => {
            tracing::error!(error = %error, "curated secret scanner initialization failed");
            return vec![CuratedSecretMatch {
                rule_id: "secret-scanner-initialization-error".to_string(),
                label: "Secret scanner unavailable; content treated as sensitive".to_string(),
            }];
        }
    };
    let mut matches = Vec::new();
    for (rule, regex) in rules {
        if regex.is_match(content)
            && !matches
                .iter()
                .any(|existing: &CuratedSecretMatch| existing.rule_id == rule.id)
        {
            matches.push(CuratedSecretMatch {
                rule_id: rule.id.to_string(),
                label: secret_rule_label(rule.id),
            });
        }
    }
    matches
}

/// 按 TS `redactSecrets()` 语义脱敏 curated secret。
///
/// `content` 是待写入日志或审计报告的文本；返回值仅替换正则中的第一个捕获组，
/// 保留边界字符，避免破坏周围上下文。
pub fn redact_curated_secrets(content: &str) -> String {
    let rules = match compiled_curated_secret_rules() {
        Ok(rules) => rules,
        Err(error) => {
            tracing::error!(error = %error, "curated secret redactor initialization failed");
            return "[REDACTED: secret scanner unavailable]".to_string();
        }
    };

    let mut redacted = content.to_string();
    for (_, regex) in rules {
        redacted = regex
            .replace_all(&redacted, |captures: &regex::Captures<'_>| {
                let Some(full_match) = captures.get(0) else {
                    return "[REDACTED]".to_string();
                };
                match captures.get(1) {
                    Some(secret) => full_match.as_str().replace(secret.as_str(), "[REDACTED]"),
                    None => "[REDACTED]".to_string(),
                }
            })
            .to_string();
    }
    redacted
}

fn compiled_curated_secret_rules() -> &'static Result<Vec<(CuratedSecretRule, Regex)>, String> {
    static RULES: OnceLock<Result<Vec<(CuratedSecretRule, Regex)>, String>> = OnceLock::new();
    RULES.get_or_init(|| {
        curated_secret_rules()
            .into_iter()
            .map(|rule| {
                let rule_id = rule.id;
                Regex::new(rule.pattern)
                    .map(|regex| (rule, regex))
                    .map_err(|error| {
                        format!(
                            "curated secret regex '{}' failed to compile: {error}",
                            rule_id
                        )
                    })
            })
            .collect()
    })
}

/// 将规则 ID 转为用户可读标签。
fn secret_rule_label(rule_id: &str) -> String {
    rule_id
        .split('-')
        .map(|part| match part {
            "aws" => "AWS".to_string(),
            "gcp" => "GCP".to_string(),
            "api" => "API".to_string(),
            "pat" => "PAT".to_string(),
            "ad" => "AD".to_string(),
            "tf" => "TF".to_string(),
            "oauth" => "OAuth".to_string(),
            "npm" => "NPM".to_string(),
            "pypi" => "PyPI".to_string(),
            "jwt" => "JWT".to_string(),
            "github" => "GitHub".to_string(),
            "gitlab" => "GitLab".to_string(),
            "openai" => "OpenAI".to_string(),
            "digitalocean" => "DigitalOcean".to_string(),
            "huggingface" => "HuggingFace".to_string(),
            "hashicorp" => "HashiCorp".to_string(),
            "sendgrid" => "SendGrid".to_string(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 返回 TS curated secret 规则。
fn curated_secret_rules() -> Vec<CuratedSecretRule> {
    vec![
        CuratedSecretRule {
            id: "aws-access-token",
            pattern: r"\b((?:A3T[A-Z0-9]|AKIA|ASIA|ABIA|ACCA)[A-Z2-7]{16})\b",
        },
        CuratedSecretRule {
            id: "gcp-api-key",
            pattern: r#"\b(AIza[\w-]{35})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "azure-ad-client-secret",
            pattern: r#"(?m)(?:^|[\\'"\x60\s>=:(,)])([a-zA-Z0-9_~.]{3}\dQ~[a-zA-Z0-9_~.-]{31,34})(?:$|[\\'"\x60\s<),])"#,
        },
        CuratedSecretRule {
            id: "digitalocean-pat",
            pattern: r#"\b(dop_v1_[a-f0-9]{64})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "digitalocean-access-token",
            pattern: r#"\b(doo_v1_[a-f0-9]{64})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "poemai-api-key",
            pattern: r#"\b(sk-ant-api03-[a-zA-Z0-9_\-]{93}AA)(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "poemai-admin-api-key",
            pattern: r#"\b(sk-ant-admin01-[a-zA-Z0-9_\-]{93}AA)(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "openai-api-key",
            pattern: r#"\b(sk-(?:proj|svcacct|admin)-(?:[A-Za-z0-9_-]{74}|[A-Za-z0-9_-]{58})T3BlbkFJ(?:[A-Za-z0-9_-]{74}|[A-Za-z0-9_-]{58})\b|sk-[a-zA-Z0-9]{20}T3BlbkFJ[a-zA-Z0-9]{20})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "huggingface-access-token",
            pattern: r#"\b(hf_[a-zA-Z]{34})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "github-pat",
            pattern: r"ghp_[0-9a-zA-Z]{36}",
        },
        CuratedSecretRule {
            id: "github-fine-grained-pat",
            pattern: r"github_pat_\w{82}",
        },
        CuratedSecretRule {
            id: "github-app-token",
            pattern: r"(?:ghu|ghs)_[0-9a-zA-Z]{36}",
        },
        CuratedSecretRule {
            id: "github-oauth",
            pattern: r"gho_[0-9a-zA-Z]{36}",
        },
        CuratedSecretRule {
            id: "github-refresh-token",
            pattern: r"ghr_[0-9a-zA-Z]{36}",
        },
        CuratedSecretRule {
            id: "gitlab-pat",
            pattern: r"glpat-[\w-]{20}",
        },
        CuratedSecretRule {
            id: "gitlab-deploy-token",
            pattern: r"gldt-[0-9a-zA-Z_\-]{20}",
        },
        CuratedSecretRule {
            id: "slack-bot-token",
            pattern: r"xoxb-[0-9]{10,13}-[0-9]{10,13}[a-zA-Z0-9-]*",
        },
        CuratedSecretRule {
            id: "slack-user-token",
            pattern: r"xox[pe](?:-[0-9]{10,13}){3}-[a-zA-Z0-9-]{28,34}",
        },
        CuratedSecretRule {
            id: "slack-app-token",
            pattern: r"(?i)xapp-\d-[A-Z0-9]+-\d+-[a-z0-9]+",
        },
        CuratedSecretRule {
            id: "twilio-api-key",
            pattern: r"SK[0-9a-fA-F]{32}",
        },
        CuratedSecretRule {
            id: "sendgrid-api-token",
            pattern: r#"\b(SG\.[a-zA-Z0-9=_\-.]{66})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "npm-access-token",
            pattern: r#"\b(npm_[a-zA-Z0-9]{36})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "pypi-upload-token",
            pattern: r"pypi-AgEIcHlwaS5vcmc[A-Za-z0-9_-]{50,1000}",
        },
        CuratedSecretRule {
            id: "databricks-api-token",
            pattern: r#"\b(dapi[a-f0-9]{32}(?:-\d)?)(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "hashicorp-tf-api-token",
            pattern: r"[a-zA-Z0-9]{14}\.atlasv1\.[a-zA-Z0-9\-_=]{60,70}",
        },
        CuratedSecretRule {
            id: "pulumi-api-token",
            pattern: r#"\b(pul-[a-f0-9]{40})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "postman-api-token",
            pattern: r#"\b(PMAK-[a-fA-F0-9]{24}-[a-fA-F0-9]{34})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "grafana-api-key",
            pattern: r#"\b(eyJrIjoi[A-Za-z0-9+/]{70,400}={0,3})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "grafana-cloud-api-token",
            pattern: r#"\b(glc_[A-Za-z0-9+/]{32,400}={0,3})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "grafana-service-account-token",
            pattern: r#"\b(glsa_[A-Za-z0-9]{32}_[A-Fa-f0-9]{8})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "sentry-user-token",
            pattern: r#"\b(sntryu_[a-f0-9]{64})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "sentry-org-token",
            pattern: r"\bsntrys_eyJpYXQiO[a-zA-Z0-9+/]{10,200}(?:LCJyZWdpb25fdXJs|InJlZ2lvbl91cmwi|cmVnaW9uX3VybCI6)[a-zA-Z0-9+/]{10,200}={0,2}_[a-zA-Z0-9+/]{43}",
        },
        CuratedSecretRule {
            id: "stripe-access-token",
            pattern: r#"\b((?:sk|rk)_(?:test|live|prod)_[a-zA-Z0-9]{10,99})(?:[`'"\s;]|\\[nr]|$)"#,
        },
        CuratedSecretRule {
            id: "shopify-access-token",
            pattern: r"shpat_[a-fA-F0-9]{32}",
        },
        CuratedSecretRule {
            id: "shopify-shared-secret",
            pattern: r"shpss_[a-fA-F0-9]{32}",
        },
        CuratedSecretRule {
            id: "private-key",
            pattern: r"(?is)-----BEGIN[ A-Z0-9_-]{0,100}PRIVATE KEY(?: BLOCK)?-----.{64,}?-----END[ A-Z0-9_-]{0,100}PRIVATE KEY(?: BLOCK)?-----",
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 secret 扫描。
    #[test]
    fn secret_scanning() {
        let scanner = SecretScanner::new();
        let findings = scanner.scan("sk-abc123def456", "test");
        assert!(!findings.is_empty());
        assert!(findings[0].message.contains("OpenAI API Key"));
    }

    /// 校验 secret 脱敏。
    #[test]
    fn secret_masking() {
        let masked = mask_secret("sk-abc123def456");
        assert!(masked.starts_with("sk-a"));
        assert!(masked.contains("*"));
        assert!(!masked.contains("123def456"));
    }

    /// 校验 secret 检测。
    #[test]
    fn secret_detection() {
        assert!(contains_secret("sk-abc123"));
        assert!(contains_secret("AKIA1234567890ABCDEF"));
        assert!(contains_secret("ghp_123456789012345678901234567890123456"));
        assert!(!contains_secret("normal text"));
    }

    /// 校验短 secret 脱敏。
    #[test]
    fn short_secret_masking() {
        let masked = mask_secret("abc");
        assert_eq!(masked, "***");
    }

    /// 校验私钥检测。
    #[test]
    fn private_key_detection() {
        let scanner = SecretScanner::new();
        let findings = scanner.scan("-----BEGIN RSA PRIVATE KEY-----", "test");
        assert!(!findings.is_empty());
    }

    /// 校验 curated scanner 对齐 TS team memory secret 规则，不返回 secret 原文。
    #[test]
    fn curated_secret_scanner_detects_ts_rules_without_leaking_values() {
        let token = "ghp_123456789012345678901234567890123456";
        let matches = scan_curated_secrets(&format!("token {token}"));
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].rule_id, "github-pat");
        assert_eq!(matches[0].label, "GitHub PAT");
        assert!(!matches[0].label.contains(token));
    }

    /// 校验 curated scanner 覆盖 TS 规则表中的多类新增规则。
    #[test]
    fn curated_secret_scanner_detects_full_rule_examples() {
        let scanner = CuratedSecretScanner::new();
        let examples = [
            ("DigitalOcean PAT", format!("dop_v1_{}", "a".repeat(64))),
            (
                "OpenAI API Key",
                format!("sk-proj-{}T3BlbkFJ{} ", "A".repeat(74), "B".repeat(74)),
            ),
            ("Slack App Token", "xapp-1-ABCDEF-2-abcdef".to_string()),
            ("SendGrid API Token", format!("SG.{} ", "a".repeat(66))),
            (
                "Stripe Access Token",
                "sk_live_1234567890abcdef".to_string(),
            ),
            ("Shopify Access Token", format!("shpat_{}", "a".repeat(32))),
        ];
        for (label, content) in examples {
            let matches = scanner.scan(&content);
            assert!(
                matches.iter().any(|item| item.label == label),
                "expected label {label} in {matches:?}"
            );
        }
    }

    /// 校验 curated scanner 按规则去重。
    #[test]
    fn curated_secret_scanner_deduplicates_rule_matches() {
        let matches = scan_curated_secrets(
            "ghp_123456789012345678901234567890123456 ghp_abcdefghijklmnopqrstuvwx123456789012",
        );
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].label, "GitHub PAT");
    }

    /// 校验 curated secret 脱敏只替换 secret 捕获组并保留边界字符。
    #[test]
    fn curated_secret_redaction_preserves_context() {
        let token = "ghp_123456789012345678901234567890123456";
        let redacted = redact_curated_secrets(&format!("token='{token}'; keep"));
        assert!(!redacted.contains(token));
        assert!(redacted.contains("[REDACTED]"));
        assert!(redacted.contains("keep"));
    }

    /// 校验普通 scanner 不返回 secret 原文。
    #[test]
    fn scanner_does_not_embed_secret_value() {
        let token = "ghp_123456789012345678901234567890123456";
        let scanner = SecretScanner::new();
        let findings = scanner.scan(&format!("token {token}"), "team-memory");
        assert!(!findings.is_empty());
        assert!(
            findings
                .iter()
                .all(|finding| !finding.message.contains(token))
        );
    }
}
