use crate::{CliContext, CliError};
use poem_config::{ResolvedSettingSourceKind, ResolvedSettingsSource};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

const HOOK_EVENT_ORDER: &[&str] = &[
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionDenied",
    "Notification",
    "UserPromptSubmit",
    "SessionStart",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "PreCompact",
    "PostCompact",
    "SessionEnd",
    "PermissionRequest",
    "Setup",
    "TeammateIdle",
    "TaskCreated",
    "TaskCompleted",
    "Elicitation",
    "ElicitationResult",
    "ConfigChange",
    "InstructionsLoaded",
    "WorktreeCreate",
    "WorktreeRemove",
    "CwdChanged",
    "FileChanged",
];

/// 渲染 `/hooks`。
///
/// 非 TUI 命令渲染与 TUI 对话框相同的只读目录。
pub fn render_hooks(context: &CliContext) -> Result<String, CliError> {
    let snapshot = collect_hooks_snapshot(context);
    let mut lines = vec![
        "hooks: read-only HooksConfigMenu catalog".to_string(),
        format!(
            "hooks_total={};events_total={};matchers_total={};sources_total={}",
            snapshot.total_hooks,
            snapshot.events.len(),
            snapshot.total_matchers,
            snapshot.sources.len()
        ),
        format!(
            "disabled={};disabled_by_policy={};restricted_by_policy={}",
            snapshot.disabled, snapshot.disabled_by_policy, snapshot.restricted_by_policy
        ),
    ];

    if snapshot.disabled {
        lines.push(format!(
            "disabled_message=All hooks are currently disabled{}. You have {} configured {} that {} not running.",
            if snapshot.disabled_by_policy {
                " by a managed settings file"
            } else {
                ""
            },
            snapshot.total_hooks,
            plural(snapshot.total_hooks, "hook", "hooks"),
            plural(snapshot.total_hooks, "is", "are")
        ));
        lines.push("disabled_effect=No hook commands will execute".to_string());
        lines.push("disabled_effect=StatusLine will not be displayed".to_string());
        lines.push(
            "disabled_effect=Tool operations will proceed without hook validation".to_string(),
        );
        if !snapshot.disabled_by_policy {
            lines.push(
                "disabled_hint=To re-enable hooks, remove \"disableAllHooks\" from settings.json or ask Poem."
                    .to_string(),
            );
        }
    }

    if snapshot.restricted_by_policy {
        lines.push("policy_notice=Hooks Restricted by Policy; only hooks from managed settings can run; user-defined hooks from ~/.poem/settings.json, .poem/settings.json, and .poem/settings.local.json are blocked".to_string());
    }

    if snapshot.total_hooks == 0 {
        lines.push("title=Hooks;subtitle=0 hooks configured".to_string());
        lines.push(
            "empty_hint=This menu is read-only. To add or modify hooks, edit settings.json directly or ask Poem."
                .to_string(),
        );
        return Ok(lines.join("\n"));
    }

    lines.push(
        "readonly_hint=This menu is read-only. To add or modify hooks, edit settings.json directly or ask Poem. docs=https://code.poem.com/docs/en/hooks"
            .to_string(),
    );

    for source in &snapshot.sources {
        lines.push(format!(
            "source: {};path={};hooks={}",
            source.kind.as_str(),
            source
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| "<inline>".to_string()),
            source.hook_count
        ));
    }

    for (event, matchers) in &snapshot.events {
        let hook_count = matchers.values().map(|hooks| hooks.len()).sum::<usize>();
        lines.push(format!(
            "event: {};summary={};hooks={};matchers={}",
            event,
            hook_event_summary(event),
            hook_count,
            matchers.len()
        ));
        for (matcher, hooks) in matchers {
            let mut sources = hooks
                .iter()
                .map(|hook| hook_source_inline(hook.source))
                .collect::<Vec<_>>();
            sources.sort();
            sources.dedup();
            lines.push(format!(
                "matcher: event={};matcher={};hooks={};sources={}",
                event,
                if matcher.is_empty() { "(all)" } else { matcher },
                hooks.len(),
                sources.join(",")
            ));
            for hook in hooks {
                lines.push(render_hook_line(hook));
            }
        }
    }

    Ok(lines.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookCatalogEntry {
    pub name: String,
    pub event: String,
    pub matcher: String,
    pub enabled: bool,
}

/// 返回交互式 `/hooks` 浏览器使用的结构化目录。
pub fn hooks_catalog_entries(context: &CliContext) -> Vec<HookCatalogEntry> {
    let snapshot = collect_hooks_snapshot(context);
    snapshot
        .events
        .values()
        .flat_map(BTreeMap::values)
        .flatten()
        .map(|hook| HookCatalogEntry {
            name: format!(
                "{} [{} / {}]",
                one_line(&hook.display),
                hook_source_inline(hook.source),
                hook.hook_type
            ),
            event: hook.event.clone(),
            matcher: if hook.matcher.is_empty() {
                "(all)".to_string()
            } else {
                hook.matcher.clone()
            },
            enabled: hook.enabled && !snapshot.disabled,
        })
        .collect()
}

#[derive(Debug, Clone)]
struct HooksSnapshot {
    events: BTreeMap<String, BTreeMap<String, Vec<RenderedHook>>>,
    sources: Vec<RenderedHookSource>,
    total_hooks: usize,
    total_matchers: usize,
    disabled: bool,
    disabled_by_policy: bool,
    restricted_by_policy: bool,
}

#[derive(Debug, Clone)]
struct RenderedHookSource {
    kind: ResolvedSettingSourceKind,
    path: Option<PathBuf>,
    hook_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RenderedHook {
    event: String,
    matcher: String,
    hook_type: String,
    display: String,
    source: ResolvedSettingSourceKind,
    timeout: Option<u64>,
    enabled: bool,
    if_condition: Option<String>,
}

fn collect_hooks_snapshot(context: &CliContext) -> HooksSnapshot {
    let disabled = context
        .runtime_config
        .project
        .disable_all_hooks
        .or_else(|| {
            context
                .runtime_config
                .project
                .legacy_extra
                .get("disableAllHooks")
                .and_then(Value::as_bool)
        })
        .unwrap_or(false);
    let policy = context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::PolicySettings);
    let disabled_by_policy = disabled
        && policy
            .and_then(|source| {
                source.config.disable_all_hooks.or_else(|| {
                    source
                        .config
                        .legacy_extra
                        .get("disableAllHooks")
                        .and_then(Value::as_bool)
                })
            })
            .unwrap_or(false);
    let restricted_by_policy = policy
        .and_then(|source| {
            source.config.allow_managed_hooks_only.or_else(|| {
                source
                    .config
                    .legacy_extra
                    .get("allowManagedHooksOnly")
                    .and_then(Value::as_bool)
            })
        })
        .unwrap_or(false);

    let mut events: BTreeMap<String, BTreeMap<String, Vec<RenderedHook>>> = BTreeMap::new();
    let mut sources = Vec::new();
    let mut seen_files = HashSet::new();

    for source in &context.runtime_config.settings_sources {
        if !source_is_visible_in_ts_hooks_menu(source.source, restricted_by_policy) {
            continue;
        }
        if source.source != ResolvedSettingSourceKind::PolicySettings
            && let Some(path) = &source.path
        {
            let identity = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !seen_files.insert(identity) {
                continue;
            }
        }
        let hooks = collect_source_hooks(source);
        if hooks.is_empty() {
            continue;
        }
        let hook_count = hooks.len();
        sources.push(RenderedHookSource {
            kind: source.source,
            path: source.path.clone(),
            hook_count,
        });
        for hook in hooks {
            events
                .entry(hook.event.clone())
                .or_default()
                .entry(hook.matcher.clone())
                .or_default()
                .push(hook);
        }
    }

    let mut ordered_events = BTreeMap::new();
    for event in HOOK_EVENT_ORDER {
        if let Some(mut matchers) = events.remove(*event) {
            sort_matcher_hooks(&mut matchers);
            ordered_events.insert((*event).to_string(), matchers);
        }
    }
    for (event, mut matchers) in events {
        sort_matcher_hooks(&mut matchers);
        ordered_events.insert(event, matchers);
    }

    let total_hooks = ordered_events
        .values()
        .flat_map(|matchers| matchers.values())
        .map(Vec::len)
        .sum::<usize>();
    let total_matchers = ordered_events.values().map(BTreeMap::len).sum();
    sources.sort_by(|left, right| {
        source_priority(left.kind)
            .cmp(&source_priority(right.kind))
            .then_with(|| left.kind.as_str().cmp(right.kind.as_str()))
    });

    HooksSnapshot {
        events: ordered_events,
        sources,
        total_hooks,
        total_matchers,
        disabled,
        disabled_by_policy,
        restricted_by_policy,
    }
}

fn collect_source_hooks(source: &ResolvedSettingsSource) -> Vec<RenderedHook> {
    let Some(hooks_value) = source
        .config
        .hooks
        .as_ref()
        .or_else(|| source.config.legacy_extra.get("hooks"))
    else {
        return Vec::new();
    };
    let Some(events) = hooks_value.as_object() else {
        return Vec::new();
    };
    let mut hooks = Vec::new();
    for (event, matchers_value) in events {
        let Some(matchers) = matchers_value.as_array() else {
            continue;
        };
        for matcher in matchers {
            let Some(matcher_object) = matcher.as_object() else {
                continue;
            };
            let matcher_name = matcher_object
                .get("matcher")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let Some(commands) = matcher_object.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            for command in commands {
                if let Some(hook) =
                    render_hook_from_value(event, &matcher_name, source.source, command)
                {
                    hooks.push(hook);
                }
            }
        }
    }
    hooks
}

fn render_hook_from_value(
    event: &str,
    matcher: &str,
    source: ResolvedSettingSourceKind,
    value: &Value,
) -> Option<RenderedHook> {
    let object = value.as_object()?;
    let hook_type = object.get("type").and_then(Value::as_str)?.to_string();
    let display = object
        .get("statusMessage")
        .and_then(Value::as_str)
        .or_else(|| match hook_type.as_str() {
            "command" => object.get("command").and_then(Value::as_str),
            "prompt" | "agent" => object.get("prompt").and_then(Value::as_str),
            "http" => object.get("url").and_then(Value::as_str),
            "callback" => Some("callback"),
            "function" => Some("function"),
            _ => None,
        })?
        .to_string();
    Some(RenderedHook {
        event: event.to_string(),
        matcher: matcher.to_string(),
        hook_type,
        display,
        source,
        timeout: object.get("timeout").and_then(Value::as_u64),
        enabled: object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        if_condition: object
            .get("if")
            .and_then(Value::as_str)
            .filter(|condition| !condition.trim().is_empty())
            .map(ToString::to_string),
    })
}

fn sort_matcher_hooks(matchers: &mut BTreeMap<String, Vec<RenderedHook>>) {
    for hooks in matchers.values_mut() {
        hooks.sort_by(|left, right| {
            source_priority(left.source)
                .cmp(&source_priority(right.source))
                .then_with(|| left.hook_type.cmp(&right.hook_type))
                .then_with(|| left.display.cmp(&right.display))
        });
    }
}

fn render_hook_line(hook: &RenderedHook) -> String {
    let mut parts = vec![
        format!("hook: event={}", hook.event),
        format!(
            "matcher={}",
            if hook.matcher.is_empty() {
                "(all)"
            } else {
                &hook.matcher
            }
        ),
        format!("type={}", hook.hook_type),
        format!("source={}", hook.source.as_str()),
        format!("display={}", one_line(&hook.display)),
        format!("enabled={}", hook.enabled),
    ];
    if let Some(timeout) = hook.timeout {
        parts.push(format!("timeout={timeout}"));
    }
    if let Some(condition) = &hook.if_condition {
        parts.push(format!("if={}", one_line(condition)));
    }
    parts.join("\t")
}

fn source_is_visible_in_ts_hooks_menu(
    source: ResolvedSettingSourceKind,
    restricted_by_policy: bool,
) -> bool {
    if restricted_by_policy {
        return source == ResolvedSettingSourceKind::PolicySettings;
    }
    matches!(
        source,
        ResolvedSettingSourceKind::UserSettings
            | ResolvedSettingSourceKind::ProjectSettings
            | ResolvedSettingSourceKind::LocalSettings
    )
}

fn source_priority(source: ResolvedSettingSourceKind) -> usize {
    match source {
        ResolvedSettingSourceKind::UserSettings => 0,
        ResolvedSettingSourceKind::ProjectSettings => 1,
        ResolvedSettingSourceKind::LocalSettings => 2,
        ResolvedSettingSourceKind::FlagSettings => 3,
        ResolvedSettingSourceKind::PolicySettings => 4,
    }
}

fn hook_source_inline(source: ResolvedSettingSourceKind) -> &'static str {
    match source {
        ResolvedSettingSourceKind::UserSettings => "User",
        ResolvedSettingSourceKind::ProjectSettings => "Project",
        ResolvedSettingSourceKind::LocalSettings => "Local",
        ResolvedSettingSourceKind::FlagSettings => "Flag",
        ResolvedSettingSourceKind::PolicySettings => "Policy",
    }
}

fn hook_event_summary(event: &str) -> &'static str {
    match event {
        "PreToolUse" => "Before tool execution",
        "PostToolUse" => "After tool execution",
        "PostToolUseFailure" => "After tool execution fails",
        "PermissionDenied" => "After auto mode classifier denies a tool call",
        "Notification" => "When notifications are sent",
        "UserPromptSubmit" => "When the user submits a prompt",
        "SessionStart" => "When a new session is started",
        "Stop" => "Right before Poem concludes its response",
        "StopFailure" => "When the turn ends due to an API error",
        "SubagentStart" => "When a subagent (Agent tool call) is started",
        "SubagentStop" => "Right before a subagent (Agent tool call) concludes its response",
        "PreCompact" => "Before conversation compaction",
        "PostCompact" => "After conversation compaction",
        "SessionEnd" => "When a session is ending",
        "PermissionRequest" => "When a permission dialog is displayed",
        "Setup" => "Repo setup hooks for init and maintenance",
        "TeammateIdle" => "When a teammate is about to go idle",
        "TaskCreated" => "When a task is being created",
        "TaskCompleted" => "When a task is being marked as completed",
        "Elicitation" => "When an MCP server requests user input (elicitation)",
        "ElicitationResult" => "After a user responds to an MCP elicitation",
        "ConfigChange" => "When configuration files change during a session",
        "InstructionsLoaded" => "When an instruction file (POEMAI.md or rule) is loaded",
        "WorktreeCreate" => "Create an isolated worktree for VCS-agnostic isolation",
        "WorktreeRemove" => "Remove a previously created worktree",
        "CwdChanged" => "After the working directory changes",
        "FileChanged" => "When a watched file changes",
        _ => "Custom hook event",
    }
}

fn plural(count: usize, singular: &'static str, plural: &'static str) -> &'static str {
    if count == 1 { singular } else { plural }
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use poem_config::{ProjectConfig, ResolvedConfig, ResolvedSettingsSource};

    #[test]
    fn hooks_renders_read_only_hooks_config_menu_catalog() {
        let user = ProjectConfig::parse_legacy_json_sample(
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo ok","timeout":7}]}]}}"#,
        )
        .unwrap();
        let project = ProjectConfig::parse_legacy_json_sample(
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"prompt","prompt":"summarize"}]}]}}"#,
        )
        .unwrap();
        let root = std::env::temp_dir().join(format!("poem-cli-hooks-menu-{}", std::process::id()));
        let user_path = root.join("user-settings.json");
        let project_path = root.join(".poem").join("settings.json");
        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default().merge(&user).merge(&project),
            vec![user_path.clone(), project_path.clone()],
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::UserSettings,
                    user,
                    Some(user_path),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    project,
                    Some(project_path),
                ),
            ],
        );

        let message = render_hooks(&context).unwrap();
        assert!(message.contains("hooks: read-only HooksConfigMenu catalog"));
        assert!(!message.contains("interactive_menu=not-opened"));
        assert!(!message.contains("execution=not-run"));
        assert!(message.contains("hooks_total=2"));
        assert!(message.contains("event: PreToolUse;summary=Before tool execution"));
        assert!(message.contains("matcher: event=PreToolUse;matcher=Bash;hooks=1;sources=User"));
        assert!(message.contains("hook: event=PreToolUse\tmatcher=Bash\ttype=command\tsource=userSettings\tdisplay=echo ok\tenabled=true\ttimeout=7"));
        assert!(message.contains("event: Stop;summary=Right before Poem concludes its response"));
        assert!(message.contains("hook: event=Stop\tmatcher=(all)\ttype=prompt\tsource=projectSettings\tdisplay=summarize\tenabled=true"));
        assert!(!message.contains("hooks: fail-closed"));

        let entries = hooks_catalog_entries(&context);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].event, "PreToolUse");
        assert_eq!(entries[0].matcher, "Bash");
        assert!(entries[0].enabled);
    }

    #[test]
    fn hooks_reports_disabled_and_policy_restricted_state_like_ts_menu() {
        let mut merged = ProjectConfig::parse_legacy_json_sample(
            r#"{"disableAllHooks":true,"allowManagedHooksOnly":true}"#,
        )
        .unwrap();
        let policy = merged.clone();
        let user = ProjectConfig::parse_legacy_json_sample(
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo blocked"}]}]}}"#,
        )
        .unwrap();
        merged = merged.merge(&user);
        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new_with_sources(
            merged,
            Vec::new(),
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::PolicySettings,
                    policy,
                    None,
                ),
                ResolvedSettingsSource::new(ResolvedSettingSourceKind::UserSettings, user, None),
            ],
        );

        let message = render_hooks(&context).unwrap();
        assert!(
            message.contains("disabled=true;disabled_by_policy=true;restricted_by_policy=true")
        );
        assert!(message.contains("policy_notice=Hooks Restricted by Policy"));
        assert!(message.contains("hooks_total=0"));
        assert!(!message.contains("echo blocked"));
    }
}
