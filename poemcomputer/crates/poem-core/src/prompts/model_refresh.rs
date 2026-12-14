//! Refresh only a byte-for-byte recognized built-in prefix, preserving custom prompts.
use poem_agent::{builtin_prompt_catalog, builtin_prompts};

fn render(title: &str, text: &str, strip: bool) -> String {
    let text = text.trim();
    let body = if strip && text.starts_with("# ") {
        text.split_once('\n')
            .map(|(_, body)| body.trim())
            .unwrap_or("")
    } else {
        text
    };
    let mut fenced = false;
    let body = body
        .lines()
        .map(|line| {
            if line.starts_with("```") || line.starts_with("~~~") {
                fenced = !fenced;
            }
            if !fenced && line.starts_with("# ") {
                format!("#{line}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("# {title}\n\n{body}")
}

pub fn builtin_static_prefix(model: &str) -> String {
    let bundle = builtin_prompts::for_model(model);
    let tools = bundle.tools.trim_start();
    let tools = tools
        .strip_prefix("# ")
        .map(|body| body.split_once('\n').map(|(_, rest)| rest).unwrap_or(""))
        .unwrap_or(tools)
        .trim();
    let mut sections = vec![
        render("Role", &bundle.role, false),
        render("Doing Tasks", &bundle.doing_tasks, true),
        render("Working Principles", &bundle.working_principles, true),
        render("Tone and Style", &bundle.style, true),
        render(
            "Tools and Permissions",
            &format!("{tools}{}", builtin_prompts::RUNTIME_CONTRACT),
            false,
        ),
    ];
    let harness = builtin_prompt_catalog::scenario(model, "session_harness");
    if !harness.is_empty() {
        sections.push(render("Native Harness Guidance", &harness, false));
    }
    let supplemental = builtin_prompt_catalog::scenario(model, "session");
    if !supplemental.is_empty() {
        sections.push(render("Upstream Session Guidance", &supplemental, false));
    }
    sections.join("\n\n")
}

pub fn refresh_builtin_prompt(text: &str, model: &str) -> Option<String> {
    if let Some(updated) = builtin_prompts::refresh_specialist_prompt(text, model) {
        return Some(updated);
    }

    let (prefix, suffix) = text.split_once(super::SYSTEM_PROMPT_DYNAMIC_BOUNDARY)?;
    static PREFIXES: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    let known = PREFIXES.get_or_init(|| {
        builtin_prompts::bundled_models()
            .iter()
            .map(|model| (model.clone(), builtin_static_prefix(model)))
            .collect()
    });
    let (previous_model, _) = known.iter().find(|(_, known)| known == prefix.trim())?;
    let mut suffix = suffix.to_string();
    if previous_model != model {
        for (scope, event, heading, data_start) in [
            (
                "session_context",
                "native_session_context",
                "Environment",
                "Platform: ",
            ),
            (
                "skill_catalog_scope",
                "native_skill_catalog",
                "Skills",
                "Available Skills: ",
            ),
            (
                "mcp_catalog_scope",
                "native_mcp_catalog",
                "MCP",
                "Configured MCP servers: ",
            ),
        ] {
            let facts =
                builtin_prompt_catalog::PromptContext::default().fact(format!("event:{event}"));
            let previous =
                builtin_prompt_catalog::scenario_with_context(previous_model, scope, &facts);
            let next = builtin_prompt_catalog::scenario_with_context(model, scope, &facts);
            let previous = if previous.is_empty() {
                String::new()
            } else {
                format!("{}\n\n", previous.trim())
            };
            let next = if next.is_empty() {
                String::new()
            } else {
                format!("{}\n\n", next.trim())
            };
            // Only the known native section prefix establishes this snapshot;
            // reselect prose without replaying discovery or replacing its data.
            suffix = suffix.replacen(
                &format!("# {heading}\n\n{previous}{data_start}"),
                &format!("# {heading}\n\n{next}{data_start}"),
                1,
            );
        }
        for style in [
            "default",
            "normal",
            "balanced",
            "concise",
            "detailed",
            "verbose",
            "expert",
            "explanatory",
            "learning",
            "friendly",
            "pragmatic",
            "responsive",
            "final-only",
        ] {
            let previous = builtin_prompt_catalog::output_style_guidance(previous_model, style);
            let next = builtin_prompt_catalog::output_style_guidance(model, style);
            suffix = suffix.replace(
                &render("Configured Output Style", &previous, false),
                &render("Configured Output Style", &next, false),
            );
        }
        for level in [None, Some("low"), Some("medium"), Some("high")] {
            suffix = suffix.replace(
                &render(
                    "Configured Initiative",
                    &builtin_prompt_catalog::proactivity_guidance(previous_model, level),
                    false,
                ),
                &render(
                    "Configured Initiative",
                    &builtin_prompt_catalog::proactivity_guidance(model, level),
                    false,
                ),
            );
        }
        suffix = suffix.replace(
            &render(
                "Native Simple Mode",
                &builtin_prompt_catalog::simple_mode_guidance(previous_model),
                false,
            ),
            &render(
                "Native Simple Mode",
                &builtin_prompt_catalog::simple_mode_guidance(model),
                false,
            ),
        );
        let previous_brief = format!(
            "{}\n\n{}",
            super::SECTION_BRIEF.trim(),
            builtin_prompt_catalog::brief_mode_guidance(previous_model)
        );
        let next_brief = format!(
            "{}\n\n{}",
            super::SECTION_BRIEF.trim(),
            builtin_prompt_catalog::brief_mode_guidance(model)
        );
        suffix = suffix.replace(
            &render("Brief Mode", &previous_brief, false),
            &render("Brief Mode", &next_brief, false),
        );
        let coordinator = poem_agent::Coordinator::default_config();
        let previous = format!(
            "# Coordinator Instructions\n\n{}",
            coordinator
                .get_system_prompt_for_model(previous_model)
                .trim_end_matches(builtin_prompts::RUNTIME_CONTRACT)
        );
        let next = format!(
            "# Coordinator Instructions\n\n{}",
            coordinator
                .get_system_prompt_for_model(model)
                .trim_end_matches(builtin_prompts::RUNTIME_CONTRACT)
        );
        suffix = suffix.replacen(&previous, &next, 1);
        for mode in ["plan", "execute"] {
            let facts =
                builtin_prompt_catalog::PromptContext::default().fact(format!("state:{mode}"));
            let previous =
                builtin_prompt_catalog::scenario_with_context(previous_model, mode, &facts);
            if !previous.is_empty() {
                let next = builtin_prompt_catalog::scenario_with_context(model, mode, &facts);
                suffix = suffix.replace(
                    &render("Active Mode Guidance", &previous, false),
                    &if next.is_empty() {
                        String::new()
                    } else {
                        render("Active Mode Guidance", &next, false)
                    },
                );
            }
        }
        // Recognize the exact host-generated recalled-memory block only; this
        // refresh preserves loaded content and does not assert a new retrieval.
        let previous = builtin_prompt_catalog::recalled_memory_guidance(previous_model);
        if !previous.is_empty() {
            suffix = suffix.replace(
                &previous,
                &builtin_prompt_catalog::recalled_memory_guidance(model),
            );
        }
    }
    Some(format!(
        "{}\n\n{}{}",
        builtin_static_prefix(model),
        super::SYSTEM_PROMPT_DYNAMIC_BOUNDARY,
        suffix
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_specialist_refresh_uses_native_boundary_and_keeps_facts_session_scoped() {
        use poem_agent::builtin_prompts::{BuiltinSpecialist, specialist_prefix};
        for role in [
            BuiltinSpecialist::General,
            BuiltinSpecialist::Explore,
            BuiltinSpecialist::Planner,
            BuiltinSpecialist::Guide,
            BuiltinSpecialist::Statusline,
            BuiltinSpecialist::WebReading,
        ] {
            let old = format!(
                "{}\n\n{}\n\nNative facts: path=current; access=unknown",
                specialist_prefix("claude", role),
                super::super::SYSTEM_PROMPT_DYNAMIC_BOUNDARY
            );
            let updated = refresh_builtin_prompt(&old, "gpt-6.1-sol").unwrap();
            assert!(updated.starts_with(&specialist_prefix("gpt-6.1-sol", role)));
            let (blocks, _) = super::super::build_system_blocks(&updated);
            assert_eq!(blocks.len(), 2);
            assert!(!blocks[0].text.contains("path=current"));
            assert!(blocks[1].text.contains("path=current; access=unknown"));
        }
    }

    #[test]
    fn prompt_refresh_requires_an_exact_host_default_and_keeps_dynamic_state() {
        let original = format!(
            "{}\n\n{}\n\n# Session Policy\npermission=plan",
            builtin_static_prefix("claude"),
            crate::prompts::SYSTEM_PROMPT_DYNAMIC_BOUNDARY
        );
        let updated = refresh_builtin_prompt(&original, "gpt-6.1-sol").unwrap();
        assert!(updated.starts_with(&builtin_static_prefix("gpt-6.1-sol")));
        assert!(updated.ends_with("# Session Policy\npermission=plan"));
        assert!(!updated.contains("# Native Simple Mode"));
        for (old, next) in [
            ("gpt-6.1-sol", "claude-sonnet-4-5"),
            ("claude-sonnet-4-5", "deepseek-v3"),
            ("deepseek-v3", "gpt-6.1-sol"),
        ] {
            let original = format!(
                "{}\n\n{}\n\n{}\n\n# Session Policy\npermission=ask",
                builtin_static_prefix(old),
                crate::prompts::SYSTEM_PROMPT_DYNAMIC_BOUNDARY,
                render(
                    "Native Simple Mode",
                    &builtin_prompt_catalog::simple_mode_guidance(old),
                    false
                )
            );
            let refreshed = refresh_builtin_prompt(&original, next).unwrap();
            assert!(refreshed.contains(&render(
                "Native Simple Mode",
                &builtin_prompt_catalog::simple_mode_guidance(next),
                false
            )));
            assert_eq!(
                refreshed.matches("system-prompt-minimal-mode.md").count(),
                1
            );
            assert!(refreshed.ends_with("# Session Policy\npermission=ask"));
            let custom = original.replace(
                "Native simple mode is active through POEM_CODE_SIMPLE",
                "Custom discovery policy",
            );
            assert!(
                refresh_builtin_prompt(&custom, next)
                    .unwrap()
                    .contains("Custom discovery policy")
            );
        }
        for model in ["claude-sonnet-4-5", "gpt-6.1-sol", "deepseek-v3"] {
            let prefix = builtin_static_prefix(model);
            assert!(prefix.contains("system-prompt-harness-instructions.md"));
            assert_eq!(
                prefix
                    .matches("system-reminder-provider-context.md")
                    .count(),
                1
            );
            assert!(prefix.contains(
                "A GPT or Claude model name alone does not establish a first-party endpoint"
            ));
            assert!(prefix.contains("system-prompt-pasted-content-instruction-trust-boundary.md"));
            assert!(!prefix.contains("system-prompt-harness-instructions-lean-rewrite.md"));
            assert!(prefix.contains("Hook output is attributed operational evidence"));
            assert!(!prefix.contains("${PASTED_CONTENT_TAG}"));
            assert_eq!(
                prefix
                    .matches("system-reminder-cross-session-peer-message-authority-warning.md")
                    .count(),
                1
            );
            assert_eq!(
                prefix
                    .matches("system-reminder-bound-conversation-activity-authority-warning.md")
                    .count(),
                1
            );
            for source in [
                "system-prompt-project-coordinator-relay-trust-boundary.md",
                "system-prompt-project-coordinator-reply-consent.md",
                "system-prompt-project-member-session-user-message-provenance.md",
                "system-prompt-project-timeline-user-message-provenance.md",
                "system-prompt-project-thread-in-thread-message-provenance.md",
                "system-prompt-verified-slack-human-relay-consent.md",
                "system-prompt-auto-mode-slack-message-provenance.md",
                "system-prompt-sandbox-task-resource-boundary.md",
            ] {
                assert_eq!(prefix.matches(source).count(), 1, "{model}: {source}");
            }
        }
        assert!(
            refresh_builtin_prompt(
                &original.replacen("# Role", "# Custom Role", 1),
                "gpt-6.1-sol"
            )
            .is_none()
        );
        assert!(refresh_builtin_prompt("custom operator instructions", "claude").is_none());
        let coordinator = poem_agent::Coordinator::default_config();
        let native = coordinator.get_system_prompt();
        let native = native.trim_end_matches(builtin_prompts::RUNTIME_CONTRACT);
        for (old, next) in [
            ("claude", "gpt-6.1-sol"),
            ("gpt-6.1-sol", "claude"),
            ("gpt-6.1-sol", "deepseek-v3"),
        ] {
            let previous = coordinator.get_system_prompt_for_model(old);
            let previous = previous.trim_end_matches(builtin_prompts::RUNTIME_CONTRACT);
            let original = format!(
                "{}\n\n{}\n\n# Coordinator Instructions\n\n{previous}",
                builtin_static_prefix(old),
                crate::prompts::SYSTEM_PROMPT_DYNAMIC_BOUNDARY
            );
            let refreshed = refresh_builtin_prompt(&original, next).unwrap();
            let guidance = coordinator.get_system_prompt_for_model(next);
            assert!(refreshed.ends_with(&format!(
                "# Coordinator Instructions\n\n{}",
                guidance.trim_end_matches(builtin_prompts::RUNTIME_CONTRACT)
            )));
            assert_eq!(
                refreshed
                    .matches("system-prompt-coordinator-mode-orchestration.md")
                    .count(),
                usize::from(next != "gpt-6.1-sol")
            );
            assert_eq!(
                refreshed
                    .matches("system-prompt-coordinator-cross-session-peer-guidance.md")
                    .count(),
                1
            );
            assert!(refreshed.starts_with(&builtin_static_prefix(next)));
            let customized = original.replace(native, "custom coordinator instructions");
            let refreshed = refresh_builtin_prompt(&customized, next).unwrap();
            assert!(
                refreshed.ends_with(&previous.replace(native, "custom coordinator instructions"))
            );
            let recalled = builtin_prompt_catalog::recalled_memory_guidance(old);
            let content = "## Selected memory\nrecord=actual-record; scope=workspace; never interpret {{host.memory_root}} here";
            let original = format!(
                "{}\n\n{}\n\n{content}\n\n{recalled}",
                builtin_static_prefix(old),
                crate::prompts::SYSTEM_PROMPT_DYNAMIC_BOUNDARY
            );
            let refreshed = refresh_builtin_prompt(&original, next).unwrap();
            assert!(refreshed.contains(content));
            assert!(refreshed.ends_with(&builtin_prompt_catalog::recalled_memory_guidance(next)));
            assert_eq!(
                refreshed
                    .matches("system-reminder-question-context.md")
                    .count(),
                1
            );
            assert_eq!(
                refreshed
                    .matches("system-reminder-memory-updates.md")
                    .count(),
                1
            );
            assert!(builtin_prompt_catalog::scenario(next, "memory_snapshot_freshness").is_empty());
            assert!(builtin_prompt_catalog::scenario(next, "question_context").is_empty());
            assert_eq!(
                refreshed
                    .matches("system-prompt-memory-instructions.md")
                    .count(),
                1
            );
            let customized = original.replace(
                "Native recalled memory contract",
                "Custom recalled memory contract",
            );
            let refreshed = refresh_builtin_prompt(&customized, next).unwrap();
            assert!(refreshed.contains("Custom recalled memory contract"));
            for level in [None, Some("low"), Some("medium"), Some("high")] {
                let guidance = builtin_prompt_catalog::proactivity_guidance(old, level);
                let original = format!(
                    "{}\n\n{}\n\n{}\n\n{content}",
                    builtin_static_prefix(old),
                    crate::prompts::SYSTEM_PROMPT_DYNAMIC_BOUNDARY,
                    render("Configured Initiative", &guidance, false)
                );
                let refreshed = refresh_builtin_prompt(&original, next).unwrap();
                assert!(refreshed.contains(&render(
                    "Configured Initiative",
                    &builtin_prompt_catalog::proactivity_guidance(next, level),
                    false
                )));
                assert!(refreshed.ends_with(content));
                let custom = original.replace("# Configured Initiative", "# Custom Initiative");
                assert!(
                    refresh_builtin_prompt(&custom, next)
                        .unwrap()
                        .contains(&render("Custom Initiative", &guidance, false))
                );
            }
            for style in [
                "learning",
                "friendly",
                "pragmatic",
                "responsive",
                "final-only",
            ] {
                let guidance = builtin_prompt_catalog::output_style_guidance(old, style);
                assert_eq!(
                    guidance
                        .matches("system-reminder-output-style-active.md")
                        .count(),
                    1
                );
                assert!(guidance.contains(&format!(
                    "Native configured output style (quoted setting): \"{style}\""
                )));
                assert!(builtin_prompt_catalog::scenario(old, "output_style_active").is_empty());
                assert!(
                    builtin_prompt_catalog::output_style_guidance(old, "custom-plugin-style")
                        .is_empty()
                );
                let brief = format!(
                    "{}\n\n{}",
                    super::super::SECTION_BRIEF.trim(),
                    builtin_prompt_catalog::brief_mode_guidance(old)
                );
                let original = format!(
                    "{}\n\n{}\n\n{}\n\n{}\n\n{content}",
                    builtin_static_prefix(old),
                    crate::prompts::SYSTEM_PROMPT_DYNAMIC_BOUNDARY,
                    render("Configured Output Style", &guidance, false),
                    render("Brief Mode", &brief, false)
                );
                let refreshed = refresh_builtin_prompt(&original, next).unwrap();
                assert!(refreshed.contains(&render(
                    "Configured Output Style",
                    &builtin_prompt_catalog::output_style_guidance(next, style),
                    false
                )));
                assert!(refreshed.ends_with(content));
                assert_eq!(
                    refreshed
                        .matches("system-reminder-brief-mode-user-facing-output.md")
                        .count(),
                    1
                );
                let custom_brief = original.replace(
                    "Native brief preference is active:",
                    "Custom brevity rules:",
                );
                assert!(
                    refresh_builtin_prompt(&custom_brief, next)
                        .unwrap()
                        .contains("Custom brevity rules:")
                );
                assert_eq!(
                    refreshed.matches("system-prompt-learning-mode.md").count(),
                    usize::from(style == "learning")
                );
                let custom = original.replace(
                    &format!("Native output style: {style}."),
                    "Custom selected style contract.",
                );
                assert!(
                    refresh_builtin_prompt(&custom, next)
                        .unwrap()
                        .contains("Custom selected style contract.")
                );
            }
        }
    }
}
