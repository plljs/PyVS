//! Compare-and-set identity for a command selected in a GUI catalog; no permissions are granted.
use crate::{CliContext, CliError};
use poem_skills::Skill;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginCommandBinding {
    pub name: String,
    pub revision: String,
    pub workspace: String,
    pub session_id: Option<String>,
    pub session_generation: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_binding_rejects_target_revision_workspace_and_session_changes() {
        let root = tempfile::tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(root.path());
        let skill = Skill::new("suite:office", "Office", Vec::new(), "Original workflow").unwrap();
        let binding = PluginCommandBinding::capture(&context, Some("session-a"), &skill).unwrap();
        binding.verify(&context, "session-a", &skill).unwrap();
        assert!(binding.verify(&context, "session-b", &skill).is_err());
        let mut changed = skill.clone();
        changed.injection = "Updated workflow".into();
        assert!(binding.verify(&context, "session-a", &changed).is_err());
        changed = skill.clone();
        changed.name = "another:office".into();
        assert!(binding.verify(&context, "session-a", &changed).is_err());
        let other = tempfile::tempdir().unwrap();
        assert!(
            binding
                .verify(
                    &context.clone().with_workspace_root(other.path()),
                    "session-a",
                    &skill
                )
                .is_err()
        );
        PluginCommandBinding::capture(&context, None, &skill)
            .unwrap()
            .verify(&context, "new-session", &skill)
            .unwrap();
        poem_session::root_registry::advance_generation("session-a").unwrap();
        assert!(binding.verify(&context, "session-a", &skill).is_err());
    }
}
impl PluginCommandBinding {
    pub fn capture(
        context: &CliContext,
        session_id: Option<&str>,
        skill: &Skill,
    ) -> Result<Self, CliError> {
        Ok(Self {
            name: skill.name.clone(),
            revision: poem_tools::skill_catalog_revision(skill).map_err(|e| CliError::Config {
                reason: e.to_string(),
            })?,
            workspace: poem_plugins::identity::workspace_key(&context.workspace_root)
                .map_err(|reason| CliError::Config { reason })?,
            session_id: session_id.map(str::to_owned),
            session_generation: session_id
                .map(poem_session::root_registry::generation)
                .transpose()
                .map_err(|reason| CliError::Config { reason })?,
        })
    }
    pub fn verify(
        &self,
        context: &CliContext,
        session_id: &str,
        skill: &Skill,
    ) -> Result<(), CliError> {
        let current = Self::capture(context, self.session_id.as_deref(), skill)?;
        if self != &current
            || self.session_id.as_deref().is_some_and(|id| {
                id != session_id
                    || !poem_session::root_registry::generation_is_current(
                        id,
                        self.session_generation.as_deref().unwrap_or(""),
                    )
            })
        {
            return Err(CliError::Config { reason: "Plugin command, workspace, session or version changed; refresh the command menu before invoking it".into() });
        }
        Ok(())
    }
}
