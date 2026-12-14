//! 执行策略 —— 核心评估器。
//!
//! 将 Codex execpolicy 的 `Policy`（前缀规则 + 网络规则 + 启发式）
//! 与 PoemAI 权限引擎的 `PermissionPolicy`（规则评估 + 缓存）相融合。

use crate::decision::{Evaluation, ExecDecision, RuleMatch};
use crate::rule::{NetworkRule, PrefixRule, normalize_program};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 策略评估的选项。
#[derive(Clone, Debug, Default)]
pub struct ExecPolicyOptions {
    /// 是否按名称解析主机可执行文件。
    pub resolve_host_executables: bool,
}

/// 核心执行策略。
///
/// 组合三层规则：
/// 1. **前缀规则** —— 命令前缀匹配（例如 `npm install <arg>`）
/// 2. **网络规则** —— 主机 + 协议匹配（例如 `api.github.com:443`）
/// 3. **启发式回退** —— 无规则匹配时动态决策
#[derive(Clone, Debug)]
pub struct ExecPolicy {
    /// 按首个令牌索引的命令前缀规则。
    prefix_rules: HashMap<String, Vec<PrefixRule>>,
    /// 可执行令牌包含 `*` 或 `?`、无法精确查找的规则。
    wildcard_prefix_rules: Vec<PrefixRule>,
    /// 网络访问规则。
    network_rules: Vec<NetworkRule>,
    /// 用于会话级审批复用的决策缓存。
    /// 这正是**融合点** —— PoemAI 的 session_cache 与 Codex 的 Evaluation 在此汇合。
    decision_cache: HashMap<String, CachedDecision>,
    /// 缓存 TTL。
    cache_ttl: Duration,
    /// 命令规则和调用方启发式均未命中时使用的决策。
    fallback_decision: ExecDecision,
}

/// 带过期时间的缓存决策。
#[derive(Clone, Debug)]
struct CachedDecision {
    evaluation: Evaluation,
    expires_at: Instant,
}

impl ExecPolicy {
    /// 创建空策略（默认禁止一切动作）。
    pub fn empty() -> Self {
        Self::with_cache_ttl(Duration::from_secs(300))
    }

    /// 使用自定义缓存 TTL 创建。
    pub fn with_cache_ttl(cache_ttl: Duration) -> Self {
        Self {
            prefix_rules: HashMap::new(),
            wildcard_prefix_rules: Vec::new(),
            network_rules: Vec::new(),
            decision_cache: HashMap::new(),
            cache_ttl,
            fallback_decision: ExecDecision::Forbidden,
        }
    }

    /// 创建宽松策略（允许一切动作）。
    pub fn allow_all() -> Self {
        let mut policy = Self::empty();
        policy.fallback_decision = ExecDecision::Allow;
        policy
    }

    // ── 规则管理 ─────────────────────────────────────────────────────

    /// 添加前缀规则。
    pub fn add_prefix_rule(&mut self, rule: PrefixRule) {
        if rule.pattern.first.contains(['*', '?']) {
            self.wildcard_prefix_rules.push(rule);
            self.decision_cache.clear();
            return;
        }
        self.prefix_rules
            .entry(normalize_program(&rule.pattern.first))
            .or_default()
            .push(rule);
        self.decision_cache.clear();
    }

    /// 添加网络规则。
    pub fn add_network_rule(&mut self, rule: NetworkRule) {
        self.network_rules.push(rule);
        self.decision_cache.clear();
    }

    /// 返回已配置网络规则的快照。
    ///
    /// 在 I/O 边界执行策略的调用方必须将此快照与常规评估器配合使用；
    /// 向量是克隆得到的，因此策略无法在请求进行期间被篡改。
    pub fn network_rules(&self) -> Vec<NetworkRule> {
        self.network_rules.clone()
    }

    /// 合并另一个策略，并使旧规则集下缓存的决策失效。
    pub fn merge(&mut self, mut other: ExecPolicy) {
        for (program, mut rules) in other.prefix_rules.drain() {
            self.prefix_rules
                .entry(program)
                .or_default()
                .append(&mut rules);
        }
        self.wildcard_prefix_rules
            .append(&mut other.wildcard_prefix_rules);
        self.network_rules.append(&mut other.network_rules);
        self.decision_cache.clear();
    }

    /// 移除指定程序首个令牌的全部规则。
    pub fn clear_program_rules(&mut self, program: &str) {
        let program = normalize_program(program);
        self.prefix_rules.remove(&program);
        self.wildcard_prefix_rules
            .retain(|rule| rule.pattern.first != program);
        self.decision_cache.clear();
    }

    /// 清空所有规则。
    pub fn clear_all(&mut self) {
        self.prefix_rules.clear();
        self.wildcard_prefix_rules.clear();
        self.network_rules.clear();
        self.decision_cache.clear();
    }

    /// 移除过期的缓存条目。
    pub fn prune_cache(&mut self) {
        let now = Instant::now();
        self.decision_cache.retain(|_, v| v.expires_at > now);
    }

    /// 彻底清空决策缓存。
    pub fn clear_cache(&mut self) {
        self.decision_cache.clear();
    }

    // ── 评估 ────────────────────────────────────────────────────────

    /// 按策略评估一条命令。
    ///
    /// 采用三层方式：
    /// 1. 检查决策缓存（用于已批准的会话）
    /// 2. 与显式前缀规则匹配
    /// 3. 若无匹配则返回回退结果（可通过启发式规则配置）
    pub fn evaluate_command(
        &mut self,
        cmd: &[String],
        heuristics: Option<&dyn Fn(&[String]) -> ExecDecision>,
        options: &ExecPolicyOptions,
    ) -> Evaluation {
        let cache_key = self.cache_key_for_command(cmd);

        // 第 1 层：缓存检查
        if let Some(cached) = self.check_cache(&cache_key) {
            return cached;
        }

        // 第 2 层：前缀规则匹配（身份检查通过的规则 + 对带路径程序仍然适用的限制性规则）
        let mut matched = self.match_prefix_rules(cmd, options);
        for extra in self.restrictive_rules_ignoring_identity(cmd) {
            // `RuleMatch` 没有派生 `PartialEq`（是公共类型，不为这个去改它），按"匹配前缀 + 决策"判重。
            let already = matched.iter().any(|existing| match (existing, &extra) {
                (
                    RuleMatch::PrefixRuleMatch {
                        matched_prefix: a,
                        decision: da,
                        ..
                    },
                    RuleMatch::PrefixRuleMatch {
                        matched_prefix: b,
                        decision: db,
                        ..
                    },
                ) => a == b && da == db,
                _ => false,
            });
            if !already {
                matched.push(extra);
            }
        }

        let has_explicit_matches = !matched.is_empty();

        // 第 3 层：启发式回退
        let evaluation = if matched.is_empty() {
            if let Some(h) = heuristics {
                let decision = h(cmd);
                Evaluation::from_matches(vec![RuleMatch::HeuristicsRuleMatch {
                    command: cmd.to_vec(),
                    decision,
                    reason: "heuristics decision (no explicit rule matched)".to_string(),
                }])
            } else {
                Evaluation::from_matches(vec![RuleMatch::HeuristicsRuleMatch {
                    command: cmd.to_vec(),
                    decision: self.fallback_decision,
                    reason: "no matching rule and no heuristics configured".to_string(),
                }])
            }
        } else {
            Evaluation::from_matches(matched)
        };

        // 只缓存显式前缀规则给出的 Allow。启发式与 fallback 可能依赖调用方
        // 上下文；它们不在命令 token 的缓存键中，因此跨调用复用会串用授权。
        if has_explicit_matches && evaluation.decision.is_auto_approved() {
            self.cache_decision(cache_key, evaluation.clone());
        }

        evaluation
    }

    /// 评估一次网络访问请求。
    pub fn evaluate_network(
        &mut self,
        host: &str,
        protocol: crate::decision::NetworkProtocol,
    ) -> Evaluation {
        // 检查缓存
        let cache_key = format!("net:{}:{}", host, protocol as u8);
        if let Some(cached) = self.check_cache(&cache_key) {
            return cached;
        }

        let mut matched = Vec::new();
        for rule in &self.network_rules {
            if rule.matches(host, protocol) {
                matched.push(rule.to_rule_match());
            }
        }

        let evaluation = if matched.is_empty() {
            Evaluation::from_matches(vec![RuleMatch::HeuristicsRuleMatch {
                command: vec![host.to_string()],
                decision: ExecDecision::Prompt,
                reason: format!("no network rule matched for {host}"),
            }])
        } else {
            Evaluation::from_matches(matched)
        };

        // 缓存网络允许决策
        if evaluation.decision.is_auto_approved() {
            self.cache_decision(cache_key, evaluation.clone());
        }

        evaluation
    }

    /// 获取所有已配置规则的摘要。
    pub fn rule_summary(&self) -> ExecPolicySummary {
        ExecPolicySummary {
            prefix_rule_count: self.prefix_rules.values().map(|v| v.len()).sum::<usize>()
                + self.wildcard_prefix_rules.len(),
            network_rule_count: self.network_rules.len(),
            cache_entries: self.decision_cache.len(),
        }
    }

    // ── 内部辅助 ────────────────────────────────────────────────────

    fn match_prefix_rules(&self, cmd: &[String], _options: &ExecPolicyOptions) -> Vec<RuleMatch> {
        let first = match cmd.first() {
            Some(f) => normalize_program(f),
            None => return vec![],
        };

        self.prefix_rules
            .get(&first)
            .into_iter()
            .flatten()
            .chain(self.wildcard_prefix_rules.iter())
            .filter_map(|rule| rule.matches(cmd))
            .collect()
    }

    /// 命令的程序名带路径、且不在系统目录里时，裸名规则**只允许"收紧"，不允许"放宽"**：
    /// - `Forbidden` / `Prompt` 规则照样命中：把 `rm` 复制成 `./rm` 不能绕过"禁止"或"询问"；
    /// - `Allow` 规则不再命中（由 `program_identity_matches` 实现），否则仓库里放一个同名程序
    ///   就能借白名单免确认执行。
    ///
    /// 这是**不对称**的：同一个"带路径的程序不继承裸名规则"的判断，对 Allow 是收紧，对 Forbidden
    /// 却是放宽，不能对称处理。这里把"被身份检查挡掉的、非 Allow 的规则"补回来。
    fn restrictive_rules_ignoring_identity(&self, cmd: &[String]) -> Vec<RuleMatch> {
        let Some(first) = cmd.first() else {
            return vec![];
        };
        if !crate::rule::has_path_component(first) || crate::rule::is_in_system_directory(first) {
            return vec![];
        }
        let normalized = normalize_program(first);
        self.prefix_rules
            .get(&normalized)
            .into_iter()
            .flatten()
            .chain(self.wildcard_prefix_rules.iter())
            .filter(|rule| rule.decision != ExecDecision::Allow)
            .filter_map(|rule| {
                rule.pattern
                    .matches_prefix_ignoring_identity(cmd)
                    .map(|matched_prefix| RuleMatch::PrefixRuleMatch {
                        matched_prefix,
                        decision: rule.decision,
                        justification: rule.justification.clone(),
                    })
            })
            .collect()
    }

    fn cache_key_for_command(&self, cmd: &[String]) -> String {
        // 使用 JSON 数组编码：每个 token 带引号与转义，token 边界无歧义。
        // 不能用 join(" ")，否则 ["a b"] 与 ["a","b"] 会得到相同的 key。
        format!(
            "cmd:{}",
            serde_json::to_string(cmd).unwrap_or_else(|_| format!("{cmd:?}"))
        )
    }

    fn check_cache(&self, key: &str) -> Option<Evaluation> {
        let entry = self.decision_cache.get(key)?;
        if entry.expires_at > Instant::now() {
            Some(entry.evaluation.clone())
        } else {
            None
        }
    }

    fn cache_decision(&mut self, key: String, evaluation: Evaluation) {
        self.decision_cache.insert(
            key,
            CachedDecision {
                evaluation,
                expires_at: Instant::now() + self.cache_ttl,
            },
        );
    }
}

/// 执行策略状态的摘要。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecPolicySummary {
    pub prefix_rule_count: usize,
    pub network_rule_count: usize,
    pub cache_entries: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::ExecDecision;
    use crate::rule::PrefixPattern;

    #[test]
    fn windows_executable_variants_hit_program_rule() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: "cmd".into(),
                rest: vec![],
            },
            decision: ExecDecision::Allow,
            justification: None,
        });
        for program in [
            "cmd",
            "CMD",
            "CMD.EXE",
            r"C:\Windows\System32\CMD.EXE",
            "cmd.bat",
        ] {
            let eval = policy.evaluate_command(
                &[program.into(), "/c".into(), "dir".into()],
                None::<&dyn Fn(&[String]) -> ExecDecision>,
                &ExecPolicyOptions::default(),
            );
            assert_eq!(eval.decision, ExecDecision::Allow, "program {program}");
        }
    }

    #[test]
    fn rule_stored_with_path_and_extension_matches_plain_command() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: r"C:\Tools\Git.EXE".into(),
                rest: vec![],
            },
            decision: ExecDecision::Allow,
            justification: None,
        });
        let eval = policy.evaluate_command(
            &["git".into(), "status".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(eval.decision, ExecDecision::Allow);
    }

    #[test]
    fn clear_program_rules_uses_normalized_name() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: "cmd".into(),
                rest: vec![],
            },
            decision: ExecDecision::Allow,
            justification: None,
        });
        policy.clear_program_rules("CMD.EXE");
        let eval = policy.evaluate_command(
            &["cmd".into(), "/c".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(eval.decision, ExecDecision::Forbidden);
    }

    #[test]
    fn test_allow_read_then_forbid() {
        let mut policy = ExecPolicy::empty();

        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: "cat".into(),
                rest: vec![],
            },
            decision: ExecDecision::Allow,
            justification: None,
        });

        let eval = policy.evaluate_command(
            &["cat".into(), "/etc/hosts".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(eval.decision, ExecDecision::Allow);

        // 现在禁止它
        policy.clear_program_rules("cat");
        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: "cat".into(),
                rest: vec![],
            },
            decision: ExecDecision::Forbidden,
            justification: Some("security policy".into()),
        });

        let eval = policy.evaluate_command(
            &["cat".into(), "/etc/shadow".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(eval.decision, ExecDecision::Forbidden);
    }

    #[test]
    fn allow_all_really_allows_unmatched_commands() {
        let mut policy = ExecPolicy::allow_all();
        let evaluation = policy.evaluate_command(
            &["custom-tool".to_string(), "argument".to_string()],
            None,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(evaluation.decision, ExecDecision::Allow);
    }

    #[test]
    fn wildcard_executable_rules_participate_in_policy_evaluation() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: "python?".to_string(),
                rest: vec![crate::rule::PatternToken::Single("-m".to_string())],
            },
            decision: ExecDecision::Allow,
            justification: None,
        });
        let evaluation = policy.evaluate_command(
            &[
                "python3".to_string(),
                "-m".to_string(),
                "pytest".to_string(),
            ],
            None,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(evaluation.decision, ExecDecision::Allow);
    }

    #[test]
    fn cache_key_distinguishes_tokens_with_spaces() {
        let policy = ExecPolicy::empty();
        let joined = policy.cache_key_for_command(&[
            "git".into(),
            "commit".into(),
            "-m".into(),
            "release candidate".into(),
        ]);
        let split = policy.cache_key_for_command(&[
            "git".into(),
            "commit".into(),
            "-m".into(),
            "release".into(),
            "candidate".into(),
        ]);
        assert_ne!(joined, split);
    }

    #[test]
    fn cached_allow_does_not_leak_to_different_token_split() {
        let no_rule = {
            let mut policy = ExecPolicy::empty();
            policy.evaluate_command(
                &[
                    "git".into(),
                    "commit".into(),
                    "-m".into(),
                    "release".into(),
                    "candidate".into(),
                ],
                None::<&dyn Fn(&[String]) -> ExecDecision>,
                &ExecPolicyOptions::default(),
            )
        };

        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            pattern: PrefixPattern {
                first: "git".into(),
                rest: vec![
                    crate::rule::PatternToken::Single("commit".into()),
                    crate::rule::PatternToken::Single("-m".into()),
                    crate::rule::PatternToken::Single("release candidate".into()),
                ],
            },
            decision: ExecDecision::Allow,
            justification: None,
        });

        let allowed = policy.evaluate_command(
            &[
                "git".into(),
                "commit".into(),
                "-m".into(),
                "release candidate".into(),
            ],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(allowed.decision, ExecDecision::Allow);

        let split = policy.evaluate_command(
            &[
                "git".into(),
                "commit".into(),
                "-m".into(),
                "release".into(),
                "candidate".into(),
            ],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_ne!(split.decision, ExecDecision::Allow);
        assert_eq!(split.decision, no_rule.decision);
    }

    #[test]
    fn heuristic_allow_is_not_reused_for_a_restrictive_heuristic_context() {
        let mut policy = ExecPolicy::empty();
        let command = vec!["custom-tool".to_string(), "deploy".to_string()];

        let permissive = policy.evaluate_command(
            &command,
            Some(&|_: &[String]| ExecDecision::Allow),
            &ExecPolicyOptions::default(),
        );
        assert_eq!(permissive.decision, ExecDecision::Allow);

        let restrictive = policy.evaluate_command(
            &command,
            Some(&|_: &[String]| ExecDecision::Forbidden),
            &ExecPolicyOptions::default(),
        );
        assert_eq!(restrictive.decision, ExecDecision::Forbidden);
    }

    #[test]
    fn test_network_policy() {
        let mut policy = ExecPolicy::empty();
        policy.add_network_rule(NetworkRule {
            host: "trusted.example.com".into(),
            protocol: crate::decision::NetworkProtocol::Https,
            decision: ExecDecision::Allow,
            justification: None,
        });

        let eval = policy.evaluate_network(
            "trusted.example.com",
            crate::decision::NetworkProtocol::Https,
        );
        assert_eq!(eval.decision, ExecDecision::Allow);

        let eval =
            policy.evaluate_network("evil.example.com", crate::decision::NetworkProtocol::Https);
        assert_eq!(eval.decision, ExecDecision::Prompt);
    }

    fn allow_rule(first: &str, rest: &[&str]) -> PrefixRule {
        use crate::rule::{PatternToken, PrefixPattern};
        PrefixRule {
            pattern: PrefixPattern {
                first: first.into(),
                rest: rest
                    .iter()
                    .map(|token| PatternToken::Single((*token).into()))
                    .collect(),
            },
            decision: ExecDecision::Allow,
            justification: None,
        }
    }

    fn decide(policy: &mut ExecPolicy, program: &str, args: &[&str]) -> ExecDecision {
        let mut command = vec![program.to_string()];
        command.extend(args.iter().map(|arg| arg.to_string()));
        // 未命中规则时用 Prompt 兜底，和生产路径（`prompt_on_unmatched`）一致。
        policy
            .evaluate_command(
                &command,
                Some(&|_: &[String]| ExecDecision::Prompt),
                &ExecPolicyOptions::default(),
            )
            .decision
    }

    /// 修复前这些全部会被放行：规则按 basename 匹配，`Allow git status` 同样放行任意目录里
    /// 叫 `git` 的程序，仓库里任何可写目录放一个同名程序就能借白名单免确认执行。
    #[test]
    fn a_path_qualified_program_in_a_user_writable_directory_does_not_inherit_a_bare_name_rule() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(allow_rule("git", &["status"]));
        assert_eq!(
            decide(&mut policy, "git", &["status"]),
            ExecDecision::Allow,
            "the bare name still works"
        );
        for impostor in [
            "./git",
            ".\\git",
            "git/git",
            "/tmp/evil/git",
            "/home/user/project/node_modules/.bin/git",
            r"C:\Users\x\Downloads\git.exe",
            r"C:\Windows\Temp\git.exe",
            "../../bin/git",
        ] {
            assert_eq!(
                decide(&mut policy, impostor, &["status"]),
                ExecDecision::Prompt,
                "`{impostor}` must fall back to a prompt instead of inheriting the `git` allow rule"
            );
        }
    }

    /// 系统目录里的程序由操作系统管理，普通用户和仓库放不进去，所以与裸名规则等同
    /// （既有行为：`C:\Windows\System32\CMD.EXE` 匹配 `cmd` 规则）。
    #[test]
    fn programs_in_system_directories_still_match_bare_name_rules() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(allow_rule("git", &["status"]));
        policy.add_prefix_rule(allow_rule("cmd", &[]));
        for program in ["/usr/bin/git", "/bin/git", "/usr/sbin/git", "/sbin/git"] {
            assert_eq!(
                decide(&mut policy, program, &["status"]),
                ExecDecision::Allow,
                "{program}"
            );
        }
        for program in [
            r"C:\Windows\System32\CMD.EXE",
            r"c:\windows\system32\cmd.exe",
            r"D:\Windows\System32\cmd.exe",
            r"C:\Windows\SysWOW64\cmd.exe",
        ] {
            assert_eq!(
                decide(&mut policy, program, &["/c"]),
                ExecDecision::Allow,
                "{program}"
            );
        }
    }

    /// 系统目录判断不能被 `..` 段、相似目录名或子目录绕过。
    #[test]
    fn system_directory_check_cannot_be_escaped_with_dotdot_lookalikes_or_subdirectories() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(allow_rule("git", &["status"]));
        for tricky in [
            "/usr/bin/../../tmp/evil/git",
            "/usr/bin/./../tmp/git",
            "/usr/bin/subdir/git",
            "/usr/binx/git",
            "/usr/local/bin/git",
            "/opt/usr/bin/git",
            r"C:\Windows\System32\..\Temp\git.exe",
            r"C:\Windows\System32x\git.exe",
            r"C:\Windows\System32\drivers\git.exe",
            r"\\server\share\Windows\System32\git.exe",
        ] {
            assert_eq!(
                decide(&mut policy, tricky, &["status"]),
                ExecDecision::Prompt,
                "`{tricky}`"
            );
        }
    }

    /// 管理员**明确写了路径**的规则保持既有行为：两边按 basename 比较（见
    /// `rule_stored_with_path_and_extension_matches_plain_command`），因为这个方向没有被冒充的风险——
    /// 路径是管理员自己写的。
    #[test]
    fn a_rule_that_names_a_path_keeps_its_existing_lenient_matching() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(allow_rule(r"C:\Tools\Git.EXE", &["status"]));
        assert_eq!(decide(&mut policy, "git", &["status"]), ExecDecision::Allow);
        assert_eq!(
            decide(&mut policy, r"C:\Tools\git.exe", &["status"]),
            ExecDecision::Allow
        );
    }

    /// 身份检查对 `Allow` 是收紧，对 `Forbidden`/`Prompt` 却会是**放宽**：如果带路径的 `./rm` 不再命中
    /// `Forbidden rm`，就等于教人把程序复制成 `./rm` 来避开禁止。所以限制性规则对带路径程序仍然适用。
    #[test]
    fn restrictive_rules_still_apply_to_path_qualified_programs() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            decision: ExecDecision::Forbidden,
            ..allow_rule("rm", &[])
        });
        policy.add_prefix_rule(PrefixRule {
            decision: ExecDecision::Prompt,
            ..allow_rule("curl", &[])
        });
        for program in [
            "rm",
            "/bin/rm",
            "./rm",
            "/tmp/evil/rm",
            r"C:\Users\x\rm.exe",
            "../../rm",
        ] {
            assert_eq!(
                decide(&mut policy, program, &["-rf", "x"]),
                ExecDecision::Forbidden,
                "`{program}`"
            );
        }
        for program in ["curl", "/usr/bin/curl", "./curl", "/tmp/evil/curl"] {
            assert_eq!(
                decide(&mut policy, program, &["http://x"]),
                ExecDecision::Prompt,
                "`{program}`"
            );
        }
    }

    /// 同一个程序同时有 Allow 和 Forbidden 规则时，带路径的冒充者只能拿到限制性的那一条
    /// （`from_matches` 取最严的决策），拿不到 Allow。
    #[test]
    fn an_impostor_cannot_use_a_bare_name_allow_even_when_a_forbid_for_the_same_program_exists() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(allow_rule("git", &["status"]));
        policy.add_prefix_rule(PrefixRule {
            decision: ExecDecision::Forbidden,
            ..allow_rule("git", &["push"])
        });
        assert_eq!(decide(&mut policy, "git", &["status"]), ExecDecision::Allow);
        assert_eq!(
            decide(&mut policy, "./git", &["status"]),
            ExecDecision::Prompt
        );
        assert_eq!(
            decide(&mut policy, "git", &["push"]),
            ExecDecision::Forbidden
        );
        assert_eq!(
            decide(&mut policy, "./git", &["push"]),
            ExecDecision::Forbidden
        );
    }

    /// 评估结果里不能出现同一条限制性规则的重复项。
    #[test]
    fn restrictive_rules_are_not_reported_twice() {
        let mut policy = ExecPolicy::empty();
        policy.add_prefix_rule(PrefixRule {
            decision: ExecDecision::Forbidden,
            ..allow_rule("rm", &[])
        });
        let evaluation = policy.evaluate_command(
            &["/bin/rm".into(), "x".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &ExecPolicyOptions::default(),
        );
        assert_eq!(
            evaluation.matched_rules.len(),
            1,
            "{:?}",
            evaluation.matched_rules
        );
    }
}
