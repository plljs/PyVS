//! 用户输入里的技能提及（`$name`）解析与解析结果，以及技能调用记录。
//!
//! 设计取自 Codex 的 `skills/src/mentions.rs`，并按 Poem 的规则调整：
//! - 技能名按 [`SkillCatalog::find`] 的 **first-wins** 规则解析：只解析胜出的那一个，
//!   被遮蔽的同名技能不可被提及；同名冲突不是靠猜测，而是返回 [`MentionResolution::Shadowed`]。
//! - 用户提及允许触发 `disable-model-invocation` 的技能（该标志只限制**模型**主动调用）。
//! - `user_invocable == false` 或未启用的技能不能被提及。
//! - 本模块**只做解析**，不执行技能、不改提示词、不绕过 `SkillInvocationAuthorizer`；
//!   真正的调用必须仍走 `SkillRuntime::invoke`。
//!
//! 语法：
//! - `$name`：名字由 ASCII 字母、数字和 `-` `_` `.` `:` 组成（`:` 用于 `插件名:技能名`）。
//! - `$"带 空格 的名字"`：名字含空格或其他字符时用双引号。
//! - `skill://name`：显式路径形式，名字规则同 `$name`。
//! - 价格、模板变量等常见的 `$` 用法不会被误判：`$5`、`${var}`、`$ ` 都不算提及，
//!   且 `$` 前面必须是行首或非单词字符（`a$b` 不算）。
//! - 反引号包起来的代码（行内与围栏代码块）里的 `$name` 不算提及。

use crate::discovery::{Skill, SkillCatalog};
use serde::{Deserialize, Serialize};

/// 一次提及在原文里的位置与名字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMention {
    /// 提及的技能名（已去掉 `$`、引号或 `skill://` 前缀）。
    pub name: String,
    /// 原文中提及片段的字节范围（含 `$` 与引号），便于调用方把它从提示词里剥掉。
    pub span: std::ops::Range<usize>,
    /// 写法。
    pub syntax: MentionSyntax,
}

/// 提及的写法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionSyntax {
    /// `$name`
    Dollar,
    /// `$"name with spaces"`
    QuotedDollar,
    /// `skill://name`
    SkillUrl,
}

/// 解析出的提及在目录里的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionResolution<'a> {
    /// 解析到一个可由用户调用的技能。
    Resolved(&'a Skill),
    /// 目录里没有这个名字。
    NotFound,
    /// 名字存在，但被另一个先加载的同名技能遮蔽，不可被提及。
    /// `winner` 是实际生效的那一个，调用方应当提示用户它才是 `$name` 指向的技能。
    Shadowed { winner: &'a Skill },
    /// 技能存在，但不允许用户调用（`user-invocable: false`）。
    NotUserInvocable(&'a Skill),
    /// 技能存在，但已被禁用。
    Disabled(&'a Skill),
}

/// 从文本里提取所有技能提及，按出现顺序返回；同一名字多次出现只保留第一次。
///
/// 不查目录，纯文本处理；是否真的存在由 [`resolve_mention`] 决定。
pub fn extract_skill_mentions(text: &str) -> Vec<SkillMention> {
    let bytes = text.as_bytes();
    let mut mentions: Vec<SkillMention> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut i = 0;
    let mut in_inline_code = false;
    let mut in_fence = false;

    while i < bytes.len() {
        // 围栏代码块 ``` ... ```
        if bytes[i..].starts_with(b"```") {
            in_fence = !in_fence;
            i += 3;
            continue;
        }
        if in_fence {
            i += 1;
            continue;
        }
        // 行内代码 `...`
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }
        if in_inline_code {
            i += 1;
            continue;
        }

        let found = if bytes[i] == b'$' && boundary_before(text, i) {
            parse_dollar(text, i)
        } else if bytes[i..].starts_with(b"skill://") && boundary_before(text, i) {
            parse_skill_url(text, i)
        } else {
            None
        };

        match found {
            Some(mention) => {
                i = mention.span.end;
                if seen.insert(mention.name.clone()) {
                    mentions.push(mention);
                }
            }
            None => {
                // 不能按字节步进到多字节字符中间；跳到下一个字符边界。
                i += next_char_len(text, i);
            }
        }
    }
    mentions
}

/// `$`/`skill://` 前面必须是行首或非单词字符，避免把 `a$b`、`price$5` 当成提及。
fn boundary_before(text: &str, index: usize) -> bool {
    match text[..index].chars().next_back() {
        None => true,
        Some(c) => !(c.is_alphanumeric() || c == '_' || c == '$'),
    }
}

fn next_char_len(text: &str, index: usize) -> usize {
    text[index..].chars().next().map_or(1, char::len_utf8)
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')
}

/// 裸写法 `$name` 的名字必须以字母开头：`$5`、`$100.50`、`$.`、`$-x` 都不算提及，避免把金额当作技能。
///
/// 取舍：以数字开头的技能名（如 `3d-model`）不能用裸写法 `$3d-model`，要用 `$"3d-model"`
/// 或 `skill://3d-model`。`skill://` 没有金额歧义，所以它只要求以字母或数字开头。
fn valid_bare_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
}

fn valid_url_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
}

fn parse_dollar(text: &str, start: usize) -> Option<SkillMention> {
    let rest = &text[start + 1..];
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"')?;
        let name = &quoted[..end];
        if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return None;
        }
        // `$` + `"` + name + `"`
        let span_end = start + 1 + 1 + end + 1;
        return Some(SkillMention {
            name: name.to_string(),
            span: start..span_end,
            syntax: MentionSyntax::QuotedDollar,
        });
    }
    let len = rest
        .char_indices()
        .find(|(_, c)| !is_name_char(*c))
        .map_or(rest.len(), |(index, _)| index);
    let raw = &rest[..len];
    // 句末标点不属于名字：`use $review.` / `$review:`
    let name = raw.trim_end_matches(['.', ':']);
    if !valid_bare_name(name) || name.len() > 128 {
        return None;
    }
    Some(SkillMention {
        name: name.to_string(),
        span: start..start + 1 + name.len(),
        syntax: MentionSyntax::Dollar,
    })
}

fn parse_skill_url(text: &str, start: usize) -> Option<SkillMention> {
    let rest = &text["skill://".len() + start..];
    let len = rest
        .char_indices()
        .find(|(_, c)| !is_name_char(*c))
        .map_or(rest.len(), |(index, _)| index);
    let name = rest[..len].trim_end_matches(['.', ':']);
    if !valid_url_name(name) || name.len() > 128 {
        return None;
    }
    Some(SkillMention {
        name: name.to_string(),
        span: start..start + "skill://".len() + name.len(),
        syntax: MentionSyntax::SkillUrl,
    })
}

/// 把一个提及解析到目录里的技能。
///
/// 解析规则与 [`SkillCatalog::find`] 一致（first-wins）。用户提及**可以**触发
/// `disable_model_invocation == true` 的技能，因为该标志只限制模型自己调用。
pub fn resolve_mention<'a>(catalog: &'a SkillCatalog, name: &str) -> MentionResolution<'a> {
    let mut matching = catalog.skills.iter().filter(|skill| skill.name == name);
    let Some(winner) = matching.next() else {
        return MentionResolution::NotFound;
    };
    // 同名且不是同一个对象的后加载技能是被遮蔽的；winner 永远是 first-wins 的那个，
    // 所以这里只需要判断 winner 自己能不能被用户调用。
    if !winner.is_enabled {
        return MentionResolution::Disabled(winner);
    }
    if !winner.user_invocable {
        return MentionResolution::NotUserInvocable(winner);
    }
    MentionResolution::Resolved(winner)
}

/// 找出「名字存在但解析到的不是用户以为的那个」的情形：目录里该名字有多个来源。
///
/// 调用方可以据此提示用户「`$name` 指向的是 X，Y 被遮蔽了」。没有重名时返回 `None`。
pub fn shadowing_note(catalog: &SkillCatalog, name: &str) -> Option<String> {
    let shadowed: Vec<_> = catalog
        .shadowed_skills()
        .into_iter()
        .filter(|entry| entry.name == name)
        .collect();
    let first = shadowed.first()?;
    Some(format!(
        "skill \"{name}\" exists in more than one source; using {winner:?}, ignoring {ignored:?}",
        winner = first.winner_source,
        ignored = shadowed
            .iter()
            .map(|s| s.shadowed_source.clone())
            .collect::<Vec<_>>(),
    ))
}

// ---------------------------------------------------------------------------
// 调用记录
// ---------------------------------------------------------------------------

/// 技能是如何被触发的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillTrigger {
    /// 用户在输入里提及（`$name` / `skill://name`）。
    Mention,
    /// 模型调用了 `Skill` 工具。
    SkillTool,
    /// 用户用斜杠命令调用。
    Slash,
}

/// 一次技能调用的记录。**不包含技能正文或参数内容**，只记录元数据，因此可以安全地写进日志与遥测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInvocationRecord {
    /// 技能名。
    pub skill: String,
    /// 技能所在作用域的字符串形式（取自技能自身的 `scope`）。
    pub scope: String,
    /// 来源文件（若有）。
    pub source_path: Option<String>,
    /// 来自哪个插件（插件存储 ID，若有）。
    pub plugin: Option<String>,
    /// 触发方式。
    pub trigger: SkillTrigger,
    /// 所属回合。
    pub turn_id: Option<String>,
    /// 毫秒时间戳。
    pub timestamp_ms: u64,
    /// 是否带了参数（只记有无，不记内容）。
    pub args_present: bool,
}

impl SkillInvocationRecord {
    /// 从技能与触发信息构造记录。
    pub fn new(
        skill: &Skill,
        trigger: SkillTrigger,
        turn_id: Option<String>,
        timestamp_ms: u64,
        args_present: bool,
    ) -> Self {
        Self {
            skill: skill.name.clone(),
            scope: format!("{:?}", skill.scope),
            source_path: skill.source_file.clone().or_else(|| skill.path.clone()),
            // 只记插件的存储 ID。`SkillPluginMetadata` 里还有插件根目录与用户配置（可能含敏感项），
            // 不能写进日志或遥测。
            plugin: skill
                .plugin
                .as_ref()
                .and_then(|plugin| plugin.source.clone()),
            trigger,
            turn_id,
            timestamp_ms,
            args_present,
        }
    }

    /// 同一回合内同一技能同一触发方式只记一次所用的去重键。
    pub fn dedup_key(&self) -> String {
        format!(
            "{}|{}|{:?}",
            self.turn_id.as_deref().unwrap_or(""),
            self.skill,
            self.trigger
        )
    }
}

/// 调用记录的观察者。运行时在 `SkillRuntime::invoke` 返回的唯一出口调用它。
pub trait SkillInvocationObserver: Send + Sync {
    /// 收到一条调用记录。实现必须不阻塞、不 panic，也不得修改技能或提示词。
    fn on_invocation(&self, record: &SkillInvocationRecord);
}

/// 把记录写进内存、并按回合去重的观察者，用于测试与进程内统计。
#[derive(Debug, Default)]
pub struct InMemoryInvocationLog {
    records: std::sync::Mutex<Vec<SkillInvocationRecord>>,
    seen: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl InMemoryInvocationLog {
    /// 已记录的条目快照。
    pub fn records(&self) -> Vec<SkillInvocationRecord> {
        self.records
            .lock()
            .map(|records| records.clone())
            .unwrap_or_default()
    }
}

impl SkillInvocationObserver for InMemoryInvocationLog {
    fn on_invocation(&self, record: &SkillInvocationRecord) {
        let (Ok(mut seen), Ok(mut records)) = (self.seen.lock(), self.records.lock()) else {
            return;
        };
        if seen.insert(record.dedup_key()) {
            records.push(record.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<String> {
        extract_skill_mentions(text)
            .into_iter()
            .map(|m| m.name)
            .collect()
    }

    fn skill(name: &str) -> Skill {
        Skill::new(name, "desc", Vec::new(), "body").expect("skill")
    }

    #[test]
    fn extracts_plain_quoted_and_url_forms_in_order() {
        assert_eq!(
            names("please run $review then $\"Review changes\" and skill://plugin:fmt"),
            vec!["review", "Review changes", "plugin:fmt"]
        );
        let found = extract_skill_mentions("$review");
        assert_eq!(found[0].syntax, MentionSyntax::Dollar);
        assert_eq!(found[0].span, 0..7);
        let found = extract_skill_mentions("x $\"a b\" y");
        assert_eq!(found[0].syntax, MentionSyntax::QuotedDollar);
        assert_eq!(&"x $\"a b\" y"[found[0].span.clone()], "$\"a b\"");
    }

    #[test]
    fn ordinary_dollar_usage_is_not_a_mention() {
        assert!(names("it costs $5 or $100.50").is_empty());
        assert!(names("template ${var} and $ alone and $.").is_empty());
        assert!(
            names("price$review and a$b").is_empty(),
            "no word boundary before $"
        );
        assert!(
            names("$$review").is_empty(),
            "doubled dollar is an escape-like form"
        );
        assert!(
            names("$-x $_y").is_empty(),
            "bare name must start with a letter"
        );
        assert!(
            names("$3d-model").is_empty(),
            "a bare digit-leading name is ambiguous with amounts"
        );
        assert_eq!(
            names("$\"3d-model\""),
            vec!["3d-model"],
            "quoted form works for digit-leading names"
        );
        assert_eq!(
            names("skill://3d-model"),
            vec!["3d-model"],
            "url form has no amount ambiguity"
        );
    }

    #[test]
    fn code_spans_and_fences_never_mention() {
        assert!(names("use `$review` literally").is_empty());
        assert!(names("```\n$review\n```").is_empty());
        assert_eq!(names("`$a` but $b"), vec!["b"]);
        // 围栏结束后恢复识别。
        assert_eq!(names("```\n$a\n```\n$b"), vec!["b"]);
    }

    #[test]
    fn trailing_punctuation_is_not_part_of_the_name() {
        assert_eq!(names("run $review."), vec!["review"]);
        assert_eq!(names("run $review: now"), vec!["review"]);
        assert_eq!(names("(see $review)"), vec!["review"]);
        assert_eq!(names("$plugin:fmt."), vec!["plugin:fmt"]);
    }

    #[test]
    fn duplicates_are_reported_once_and_unicode_text_does_not_panic() {
        assert_eq!(names("$a and $a and $b"), vec!["a", "b"]);
        assert_eq!(
            names("请使用 $review 来检查，然后 $fmt。"),
            vec!["review", "fmt"]
        );
        assert!(names("日本語$テキスト").is_empty());
        assert!(names("").is_empty());
        assert!(names("$\"unterminated").is_empty());
        assert!(names("$\"\"").is_empty(), "empty quoted name");
    }

    #[test]
    fn resolve_uses_first_wins_and_reports_shadowing() {
        let mut catalog = SkillCatalog::default();
        let mut winner = skill("fmt");
        winner.source_file = Some("user/fmt/SKILL.md".into());
        winner.scope = crate::discovery::SkillScope::User;
        let mut loser = skill("fmt");
        loser.source_file = Some("repo/fmt/SKILL.md".into());
        loser.scope = crate::discovery::SkillScope::Repo;
        catalog.add(winner);
        catalog.add(loser);
        match resolve_mention(&catalog, "fmt") {
            MentionResolution::Resolved(s) => {
                assert_eq!(s.source_file.as_deref(), Some("user/fmt/SKILL.md"));
            }
            other => panic!("expected the first-loaded skill to win, got {other:?}"),
        }
        let note = shadowing_note(&catalog, "fmt").expect("shadowing note");
        assert!(note.contains("more than one source"), "{note}");
        assert!(shadowing_note(&catalog, "other").is_none());
        assert_eq!(
            resolve_mention(&catalog, "missing"),
            MentionResolution::NotFound
        );
    }

    #[test]
    fn user_mention_may_use_model_disabled_skills_but_not_hidden_or_disabled_ones() {
        let mut catalog = SkillCatalog::default();
        let mut model_off = skill("manual-only");
        model_off.disable_model_invocation = true;
        let mut hidden = skill("hidden");
        hidden.user_invocable = false;
        let mut off = skill("off");
        off.is_enabled = false;
        catalog.add(model_off);
        catalog.add(hidden);
        catalog.add(off);
        assert!(
            matches!(
                resolve_mention(&catalog, "manual-only"),
                MentionResolution::Resolved(_)
            ),
            "disable-model-invocation only restricts the model, not the user"
        );
        assert!(matches!(
            resolve_mention(&catalog, "hidden"),
            MentionResolution::NotUserInvocable(_)
        ));
        assert!(matches!(
            resolve_mention(&catalog, "off"),
            MentionResolution::Disabled(_)
        ));
    }

    #[test]
    fn record_carries_metadata_only_and_dedups_per_turn_and_trigger() {
        let mut s = skill("review");
        s.plugin = Some(crate::discovery::SkillPluginMetadata {
            runtime_command_binding: None,
            command_mcp_servers: Vec::new(),
            source_revision: None,
            root: "C:/secret/plugin/root".into(),
            source: Some("text-review".into()),
            data_dir: Some("C:/secret/data".into()),
            user_config: Vec::new(),
        });
        s.source_file = Some("p/SKILL.md".into());
        let record =
            SkillInvocationRecord::new(&s, SkillTrigger::Mention, Some("t1".into()), 10, true);
        assert_eq!(record.skill, "review");
        assert_eq!(record.plugin.as_deref(), Some("text-review"));
        assert!(record.args_present);
        let json = serde_json::to_string(&record).unwrap();
        assert!(
            !json.contains("body"),
            "skill body must never be recorded: {json}"
        );
        assert!(
            !json.contains("secret"),
            "plugin root and data dir must never be recorded: {json}"
        );
        assert!(json.contains("\"trigger\":\"mention\""), "{json}");

        let log = InMemoryInvocationLog::default();
        log.on_invocation(&record);
        log.on_invocation(&record);
        assert_eq!(
            log.records().len(),
            1,
            "same turn + skill + trigger is recorded once"
        );
        let other_turn =
            SkillInvocationRecord::new(&s, SkillTrigger::Mention, Some("t2".into()), 11, false);
        let other_trigger =
            SkillInvocationRecord::new(&s, SkillTrigger::SkillTool, Some("t1".into()), 12, false);
        log.on_invocation(&other_turn);
        log.on_invocation(&other_trigger);
        assert_eq!(log.records().len(), 3);
    }
}
