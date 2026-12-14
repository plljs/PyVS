//! Shared, durable goal and composition commands. Frontends only submit the returned prompt.
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use poem_session::goal::{GoalState, GoalStatus, GoalStore, session_goal_path};

pub struct GoalCommandResult {
    pub output: String,
    pub follow_up_prompt: Option<String>,
}
fn invalid(reason: impl Into<String>) -> CliError {
    CliError::InvalidInput {
        reason: reason.into(),
    }
}

pub fn execute(
    context: &mut CliContext,
    args: &[String],
    compose: bool,
) -> Result<GoalCommandResult, CliError> {
    let cursor = context.workspace_root.join(".poemai/goal-session.txt");
    let id = context
        .config
        .get("currentSessionId")
        .cloned()
        .or_else(|| {
            std::fs::read_to_string(&cursor)
                .ok()
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // SessionId accepts legacy identifiers, so validate this file-system component explicitly.
    if id.is_empty() || id.contains(['/', '\\', ':']) || id == "." || id == ".." {
        return Err(invalid(t("cli.goal.invalidSessionId")));
    }
    let session = SessionId::new(&id).map_err(|e| invalid(e.to_string()))?;
    let store = GoalStore::new(session_goal_path(&context.workspace_root, &session));
    let operation = args.first().map(String::as_str).unwrap_or("status");
    if matches!(operation, "help" | "--help") {
        return Ok(GoalCommandResult { output: "goal [start] <objective> [--token-budget N] [--max-turns N]\ngoal update <new objective>\ngoal status|pause|resume|cancel|complete <evidence>\ncompose --skills name1,name2 --agents type1,type2 <objective>\nUpdate preserves status, cumulative usage, budgets and selected capabilities. Budgets are cumulative; resume can extend them with the same options.".into(), follow_up_prompt: None });
    }
    if operation == "status" {
        if args.len() > 1 {
            return Err(invalid(t("cli.goal.statusNoArgs")));
        }
        return Ok(GoalCommandResult {
            output: match store.read().map_err(invalid)? {
                Some(state) => format!(
                    "session={id}\n{}",
                    serde_json::to_string_pretty(&state).map_err(|e| invalid(e.to_string()))?
                ),
                None => t("cli.goal.noGoal"),
            },
            follow_up_prompt: None,
        });
    }
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let lifecycle = matches!(
        operation,
        "pause" | "resume" | "cancel" | "complete" | "update"
    );
    let mut tokens = None;
    let mut turns = None;
    let mut skills = Vec::new();
    let mut agents = Vec::new();
    let mut objective = Vec::new();
    let mut index = usize::from(lifecycle || operation == "start");
    let mut literal = false;
    while index < args.len() {
        let arg = &args[index];
        if !literal && arg == "--" {
            literal = true;
            index += 1;
            continue;
        }
        if !literal && arg.starts_with("--") {
            let value = args
                .get(index + 1)
                .ok_or_else(|| invalid(format!("{arg} requires a value")))?;
            match arg.as_str() {
                "--token-budget" => {
                    tokens = Some(
                        value
                            .parse::<u64>()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or_else(|| invalid(t("cli.goal.tokenBudgetPositive")))?,
                    )
                }
                "--max-turns" => {
                    turns = Some(
                        value
                            .parse::<u32>()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or_else(|| invalid(t("cli.goal.maxTurnsPositive")))?,
                    )
                }
                "--skills" if compose && !lifecycle => {
                    skills = value
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                }
                "--agents" if compose && !lifecycle => {
                    agents = value
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                }
                _ => {
                    return Err(invalid(t_with_params(
                        "cli.goal.unknownOption",
                        &[("arg", arg.as_str())],
                    )));
                }
            }
            index += 2;
        } else {
            objective.push(arg.clone());
            index += 1;
        }
    }
    let objective = objective.join(" ");
    if !lifecycle && objective.trim().is_empty() {
        return Err(invalid(t("cli.goal.objectiveRequired")));
    }
    if lifecycle && !matches!(operation, "complete" | "update") && !objective.is_empty() {
        return Err(invalid(t("cli.goal.unexpectedArgs")));
    }
    if operation == "complete" && objective.trim().is_empty() {
        return Err(invalid(t("cli.goal.completionNeedsEvidence")));
    }
    if operation == "update" && objective.trim().is_empty() {
        return Err(invalid(t("cli.goal.updateNeedsObjective")));
    }
    if lifecycle && operation != "resume" && (tokens.is_some() || turns.is_some()) {
        return Err(invalid(t("cli.goal.budgetOptionsScope")));
    }
    if compose && !lifecycle {
        let catalog = crate::runtime::load_skill_catalog_for_runtime_with_live_mcp(context);
        for name in &skills {
            if catalog.find(name).is_none() {
                return Err(invalid(t_with_params(
                    "cli.goal.unknownSkill",
                    &[("name", name.as_str())],
                )));
            }
        }
        let definitions = crate::runtime::load_agent_definitions_for_runtime(context);
        for name in &agents {
            if !definitions.iter().any(|a| &a.agent_type == name) {
                return Err(invalid(t_with_params(
                    "cli.goal.unknownAgent",
                    &[("name", name.as_str())],
                )));
            }
        }
    }
    let state = store
        .mutate(|current| {
            if lifecycle {
                let state = current
                    .as_mut()
                    .ok_or_else(|| t("cli.goal.noGoalInSession"))?;
                match operation {
                    "update" => {
                        if matches!(state.status, GoalStatus::Complete | GoalStatus::Cancelled) {
                            return Err(t("cli.goal.cannotEditFinished"));
                        }
                        state.objective = objective.clone();
                        state.generation = uuid::Uuid::new_v4().to_string();
                    }
                    "resume" => {
                        if matches!(state.status, GoalStatus::Complete | GoalStatus::Cancelled) {
                            return Err(t("cli.goal.cannotResumeFinished"));
                        }
                        if let Some(n) = tokens {
                            state.token_budget = n;
                        }
                        if let Some(n) = turns {
                            state.max_turns = n;
                        }
                        if state.used_tokens >= state.token_budget
                            || state.used_turns >= state.max_turns
                        {
                            return Err(t("cli.goal.extendBudgetBeforeResume"));
                        }
                        state.status = GoalStatus::Active;
                        state.note.clear();
                    }
                    "pause" => {
                        if state.status != GoalStatus::Active {
                            return Err(t("cli.goal.notActive"));
                        }
                        state.status = GoalStatus::Paused;
                    }
                    "cancel" => {
                        state.status = GoalStatus::Cancelled;
                    }
                    "complete" => {
                        state.status = GoalStatus::Complete;
                        state.note = objective.clone();
                    }
                    _ => unreachable!(),
                }
            } else {
                if current.as_ref().is_some_and(|s| {
                    !matches!(s.status, GoalStatus::Complete | GoalStatus::Cancelled)
                }) {
                    return Err(t("cli.goal.unfinishedExists"));
                }
                *current = Some(GoalState {
                    generation: uuid::Uuid::new_v4().to_string(),
                    objective: objective.clone(),
                    status: GoalStatus::Active,
                    token_budget: tokens.unwrap_or(100_000),
                    used_tokens: 0,
                    max_turns: turns.unwrap_or(30),
                    used_turns: 0,
                    skills,
                    agents,
                    note: String::new(),
                });
            }
            Ok(())
        })
        .map_err(invalid)?;
    poem_session::atomic_write_text(&cursor, &id).map_err(|e| invalid(e.to_string()))?;
    context.config.insert("currentSessionId".into(), id.clone());
    let follow_up_prompt = if state.status == GoalStatus::Active {
        let prompt = store.continuation_prompt().map_err(invalid)?;
        if operation == "update" {
            let (model, _) = crate::runtime::selected_query_model(context);
            let facts = poem_agent::builtin_prompt_catalog::PromptContext::default()
                .fact("state:goal_active")
                .fact("event:native_goal_objective_updated");
            let guidance = poem_agent::builtin_prompt_catalog::scenario_with_context(
                &model,
                "goal_objective_updated",
                &facts,
            );
            prompt.map(|prompt| format!("The user updated this goal objective. The new stored objective below replaces the previous objective, within existing host permissions. Cumulative usage and budgets were preserved.\n{guidance}\n\n{prompt}"))
        } else {
            prompt
        }
    } else {
        None
    };
    Ok(GoalCommandResult {
        output: format!(
            "session={id}\n{}",
            serde_json::to_string_pretty(&state).map_err(|e| invalid(e.to_string()))?
        ),
        follow_up_prompt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn arguments(input: &str) -> Vec<String> {
        crate::parse_command_arguments(input).unwrap()
    }
    #[test]
    fn goal_lifecycle_survives_frontend_restart_and_requires_budget_extension() {
        let root = std::env::temp_dir().join(format!("poem-goal-test-{}", uuid::Uuid::new_v4()));
        let mut context = CliContext::snapshot().with_workspace_root(&root);
        let start = execute(
            &mut context,
            &arguments("start verify changes --max-turns 1 --token-budget 10"),
            false,
        )
        .unwrap();
        assert!(start.follow_up_prompt.unwrap().contains("verify changes"));
        assert!(execute(&mut context, &arguments("start another goal"), false).is_err());
        let id = SessionId::new(context.config["currentSessionId"].clone()).unwrap();
        let store = GoalStore::new(session_goal_path(&root, &id));
        assert!(execute(&mut context, &arguments("update"), false).is_err());
        assert!(
            execute(
                &mut context,
                &arguments("update revised --token-budget 20"),
                false
            )
            .is_err()
        );
        assert!(store.begin_turn().unwrap());
        store.account_tokens(10).unwrap();
        assert!(!store.begin_turn().unwrap());
        let mut restarted = CliContext::snapshot().with_workspace_root(&root);
        assert!(
            execute(&mut restarted, &arguments("status"), false)
                .unwrap()
                .output
                .contains("paused")
        );
        assert!(execute(&mut restarted, &arguments("resume"), false).is_err());
        let before = store.read().unwrap().unwrap();
        let old_query = store
            .clone()
            .with_generation(Some(before.generation.clone()));
        let edited = execute(
            &mut restarted,
            &arguments("update revised objective"),
            false,
        )
        .unwrap();
        assert!(edited.follow_up_prompt.is_none());
        let state = store.read().unwrap().unwrap();
        assert_eq!(state.objective, "revised objective");
        assert_eq!(state.status, before.status);
        assert_eq!(
            (
                state.used_tokens,
                state.used_turns,
                state.token_budget,
                state.max_turns
            ),
            (
                before.used_tokens,
                before.used_turns,
                before.token_budget,
                before.max_turns
            )
        );
        assert_ne!(state.generation, before.generation);
        assert!(
            old_query
                .model_update(GoalStatus::Complete, "evidence for old objective")
                .is_err()
        );
        assert!(
            execute(
                &mut restarted,
                &arguments("resume --max-turns 3 --token-budget 100"),
                false
            )
            .unwrap()
            .follow_up_prompt
            .is_some()
        );
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            restarted.runtime_config.project.api.model = Some(model.into());
            restarted.runtime_config.project.fast_mode = Some(false);
            let before = store.read().unwrap().unwrap();
            let edited = execute(
                &mut restarted,
                &arguments("update verify revised current scope"),
                false,
            )
            .unwrap();
            let prompt = edited.follow_up_prompt.unwrap();
            assert!(prompt.contains("The user updated this goal objective."));
            assert!(prompt.contains("verify revised current scope"));
            assert_eq!(
                prompt.matches("objective_updated.md").count(),
                usize::from(model.starts_with("gpt"))
            );
            assert!(!prompt.contains("{{ objective }}"));
            let after = store.read().unwrap().unwrap();
            assert_eq!(after.status, GoalStatus::Active);
            assert_eq!(
                (
                    after.used_tokens,
                    after.used_turns,
                    after.token_budget,
                    after.max_turns
                ),
                (
                    before.used_tokens,
                    before.used_turns,
                    before.token_budget,
                    before.max_turns
                )
            );
            assert_eq!((after.skills, after.agents), (before.skills, before.agents));
            assert!(
                poem_agent::builtin_prompt_catalog::scenario(model, "goal_objective_updated")
                    .is_empty()
            );
        }
        restarted.runtime_config.project.api.model = Some("gpt-6.1-sol".into());
        restarted.runtime_config.project.fast_mode = Some(true);
        let (actual_model, _) = crate::runtime::selected_query_model(&restarted);
        let edited = execute(
            &mut restarted,
            &arguments("update preserve routed model choice"),
            false,
        )
        .unwrap();
        assert_eq!(
            edited
                .follow_up_prompt
                .unwrap()
                .contains("objective_updated.md"),
            poem_agent::builtin_prompts::family(&actual_model) == "gpt"
        );
        execute(&mut restarted, &arguments("pause"), false).unwrap();
        assert!(execute(&mut restarted, &arguments("complete"), false).is_err());
        execute(&mut restarted, &arguments("complete tests passed"), false).unwrap();
        assert!(
            execute(
                &mut restarted,
                &arguments("update cannot replace completed evidence"),
                false
            )
            .is_err()
        );
        assert!(execute(&mut restarted, &arguments("resume"), false).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn composition_rejects_missing_capabilities_before_creating_goal() {
        let root = std::env::temp_dir().join(format!("poem-compose-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(&root);
        assert!(
            execute(
                &mut context,
                &arguments("--skills definitely_missing_skill verify"),
                true
            )
            .is_err()
        );
        assert!(!root.join(".poemai/goal-session.txt").exists());
        assert!(
            execute(
                &mut context,
                &arguments("--agents definitely_missing_agent verify"),
                true
            )
            .is_err()
        );
        context.allow_write = false;
        assert!(execute(&mut context, &arguments("start verify"), false).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
