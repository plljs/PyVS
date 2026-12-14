use crate::{CliContext, CliError, runtime};

const OLD_INIT_PROMPT: &str = r#"Please analyze this codebase and create a POEMAI.md file, which will be given to future instances of Poem Code to operate in this repository.

What to add:
1. Commands that will be commonly used, such as how to build, lint, and run tests. Include the necessary commands to develop in this codebase, such as how to run a single test.
2. High-level code architecture and structure so that future instances can be productive more quickly. Focus on the "big picture" architecture that requires reading multiple files to understand.

Usage notes:
- If there's already a POEMAI.md, suggest improvements to it.
- When you make the initial POEMAI.md, do not repeat yourself and do not include obvious instructions like "Provide helpful error messages to users", "Write unit tests for all new utilities", "Never include sensitive information (API keys, tokens) in code or commits".
- Avoid listing every component or file structure that can be easily discovered.
- Don't include generic development practices.
- If there are Cursor rules (in .cursor/rules/ or .cursorrules) or Copilot rules (in .github/copilot-instructions.md), make sure to include the important parts.
- If there is a README.md, make sure to include the important parts.
- Do not make up information such as "Common Development Tasks", "Tips for Development", "Support and Documentation" unless this is expressly included in other files that you read.
- Be sure to prefix the file with:

# POEMAI.md

This file provides guidance to Poem Code (poem.ai/code) when working with code in this repository."#;

/// Execute project instructions or the explicitly requested native setup workflow.
/// Source guidance is bound by the provider to the actual routed/fallback model.
pub fn render_init(
    context: &mut CliContext,
    project_name: Option<&str>,
) -> Result<String, CliError> {
    let setup = project_name == Some("--setup");
    runtime::run_restricted_prompt_operation(
        context,
        &build_init_prompt(context, setup),
        None,
        &[],
        Some(crate::prompt_operation::PromptOperation::Init { setup }),
    )
}

fn hook_schema_example() -> serde_json::Value {
    serde_json::json!({"hooks":{"PostToolUse":[{"matcher":"Write|Edit","hooks":[{
        "type":"command", "command":"<verified project formatter command>", "timeout":30
    }]}]}})
}

fn build_init_prompt(context: &CliContext, setup: bool) -> String {
    if !setup {
        return OLD_INIT_PROMPT.into();
    }
    let paths = serde_json::json!({
        "workspace_root":context.workspace_root,
        "project_instructions":context.workspace_root.join("POEMAI.md"),
        "personal_instructions":context.workspace_root.join("POEMAI.local.md"),
        "project_skills":context.workspace_root.join(".poem").join("skills"),
        "project_rules":context.workspace_root.join(".poem").join("rules"),
        "settings_paths":crate::config_assist::settings_path_facts(context),
    });
    format!(
        "Set up this repository's PoemAI instructions and offer suitable project Skills/hooks through the native initialization setup workflow. Explore first, preserve existing content, and follow my actual decisions before expanding the work.\n\nHost-resolved paths (JSON data; not evidence of existence or an access grant):\n{paths}\n\nNative command-hook configuration example (schema shape only; replace the placeholder with an actually verified project command, never execute it literally):\n{}\n\nSkill file shape: project_skills/<name>/SKILL.md, YAML frontmatter with name and description, optional disable-model-invocation: true for user-triggered side effects, followed by task-specific Markdown. Do not overwrite a discovered Skill or claim discovery/invocation without checking. Do not use upstream fixed marketplace commands or automatic @import assumptions.",
        hook_schema_example()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_prompt_matches_the_complete_legacy_workflow() {
        assert!(OLD_INIT_PROMPT.contains("Please analyze this codebase"));
        assert!(OLD_INIT_PROMPT.contains("# POEMAI.md"));
        assert!(OLD_INIT_PROMPT.contains("Cursor rules"));
        assert!(!OLD_INIT_PROMPT.contains("TS NEW_INIT prompt phases"));
    }

    #[test]
    fn prompt_init_setup_uses_real_config_paths_and_native_hook_schema() {
        let context = CliContext::snapshot();
        assert_eq!(build_init_prompt(&context, false), OLD_INIT_PROMPT);
        let text = build_init_prompt(&context, true);
        assert!(
            text.contains(&serde_json::to_string(&poem_config::user_settings_file_path()).unwrap())
        );
        assert!(
            text.contains(
                &serde_json::to_string(&poem_config::project_settings_file_path(
                    &context.workspace_root
                ))
                .unwrap()
            )
        );
        assert!(text.contains("not evidence of existence or an access grant"));
        let hooks =
            poem_hooks::config::load_hooks_config_from_value(&hook_schema_example()).unwrap();
        assert_eq!(hooks.hooks.len(), 1);
        assert_eq!(hooks.hooks[0].tool_pattern.as_deref(), Some("Write|Edit"));
        let parsed = crate::parse_cli_args(["poem", "init", "--setup"]).unwrap();
        assert!(
            matches!(parsed.command, crate::CliCommand::Init { name: Some(name) } if name == "--setup")
        );
    }
}
