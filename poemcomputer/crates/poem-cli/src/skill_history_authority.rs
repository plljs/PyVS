//! Validate persisted Skill instructions without re-expanding executable snippets.
use poem_i18n::t;
use poem_protocol::Message;
use poem_tools::SkillInvocationAuthorizer;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(super) struct SkillHistoryAuthority {
    context: crate::CliContext,
    leases: Mutex<BTreeMap<String, Arc<crate::skill_source_guard::CatalogAuthority>>>,
    providers: Vec<super::ConnectedMcpRuntimeProvider>,
}

impl SkillHistoryAuthority {
    pub(super) fn new(context: &crate::CliContext) -> Self {
        Self {
            context: context.clone(),
            leases: Mutex::new(BTreeMap::new()),
            providers: Vec::new(),
        }
    }

    pub(super) fn with_providers(
        mut self,
        providers: Vec<super::ConnectedMcpRuntimeProvider>,
    ) -> Self {
        self.providers = providers;
        self
    }

    fn check(&self, messages: &[Message]) -> Result<(), String> {
        let bindings = messages
            .iter()
            .flat_map(|message| &message.skill_context)
            .collect::<Vec<_>>();
        if bindings.is_empty() {
            return Ok(());
        }
        if bindings.len() > 1024 {
            return Err(t("cli.skillHistoryAuthority.tooManyBindings"));
        }
        let mut providers = self.providers.clone();
        let leases = self
            .context
            .mcp_runtime
            .lock()
            .map_err(|_| t("cli.skillHistoryAuthority.mcpUnavailable"))?
            .provider_leases(&self.context);
        for (server_name, provider) in leases {
            if !providers
                .iter()
                .any(|current| current.server_name == server_name)
            {
                providers.push(super::ConnectedMcpRuntimeProvider {
                    server_name,
                    provider,
                });
            }
        }
        let catalog =
            super::load_skill_catalog_for_runtime_with_mcp_providers(&self.context, &providers);
        let mut seen = BTreeMap::new();
        for message in messages {
            for binding in &message.skill_context {
                if binding.schema_version != 1 || binding.name.is_empty() {
                    return Err(t("cli.skillHistoryAuthority.unsupportedBinding"));
                }
                if let Some(previous) = seen.insert(&binding.name, &binding.catalog_revision) {
                    if previous != &binding.catalog_revision {
                        return Err(t("cli.skillHistoryAuthority.conflictingVersions"));
                    }
                }
                if seen.len() > 128 {
                    return Err(t("cli.skillHistoryAuthority.tooManySources"));
                }
                if let Some(revision) = &binding.expanded_content_revision {
                    if !message.is_meta
                        || message.role != poem_protocol::MessageRole::User
                        || !matches!(
                            message.content.as_slice(),
                            [poem_protocol::ContentBlock::Text { .. }]
                        )
                        || poem_tools::skill_content_revision(&message.text_content()) != *revision
                    {
                        return Err(t("cli.skillHistoryAuthority.instructionsModified"));
                    }
                }
                let mut matching = catalog
                    .skills
                    .iter()
                    .chain(&catalog.conditional_skills)
                    .filter(|skill| skill.name == binding.name);
                let skill = matching
                    .next()
                    .ok_or_else(|| t("cli.skillHistoryAuthority.skillRemoved"))?;
                if matching.next().is_some() || !skill.is_enabled {
                    return Err(t("cli.skillHistoryAuthority.disabledOrAmbiguous"));
                }
                if poem_tools::skill_catalog_revision(skill).map_err(|e| e.to_string())?
                    != binding.catalog_revision
                {
                    return Err(t("cli.skillHistoryAuthority.sourceChanged"));
                }
                let authority = {
                    let mut leases = self
                        .leases
                        .lock()
                        .map_err(|_| t("cli.skillHistoryAuthority.lockPoisoned"))?;
                    leases
                        .entry(binding.name.clone())
                        .or_insert_with(|| {
                            Arc::new(
                                crate::skill_source_guard::CatalogAuthority::capture(
                                    &self.context,
                                    &catalog,
                                )
                                .with_mcp_providers(
                                    providers.iter().map(|source| {
                                        (source.server_name.clone(), source.provider.clone())
                                    }),
                                ),
                            )
                        })
                        .clone()
                };
                authority.check(skill).map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_core::real_loop::QueryContextAuthority;
    #[test]
    fn historical_skill_checks_body_version_and_live_disable_without_expansion() {
        let root = tempfile::tempdir().unwrap();
        let name = format!("history-{}", uuid::Uuid::new_v4());
        let dir = root.path().join(".poem/skills").join(&name);
        std::fs::create_dir_all(&dir).unwrap();
        // Give this fixture its own nearest project source; a temp directory
        // under the OS profile must not discover a real ancestor settings file.
        std::fs::write(root.path().join(".poem/settings.json"), "{}").unwrap();
        let sentinel = root.path().join("must-not-execute");
        let source = format!(
            "---\nname: {name}\ndescription: history fixture\n---\nInstruction !`echo executed > {}`",
            sentinel.display()
        );
        std::fs::write(dir.join("SKILL.md"), source).unwrap();
        let context = crate::CliContext::snapshot().with_workspace_root(root.path());
        let catalog = super::super::load_skill_catalog_for_runtime_with_live_mcp(&context);
        let skill = catalog
            .skills
            .iter()
            .find(|skill| skill.name == name)
            .unwrap();
        let mut message = Message::text(
            poem_protocol::MessageRole::User,
            "already expanded instructions",
        )
        .with_meta(true);
        message
            .skill_context
            .push(poem_protocol::SkillContextBinding {
                schema_version: 1,
                name: name.clone(),
                catalog_revision: poem_tools::skill_catalog_revision(skill).unwrap(),
                expanded_content_revision: Some(poem_tools::skill_content_revision(
                    &message.text_content(),
                )),
            });
        let authority = SkillHistoryAuthority::new(&context);
        authority.validate(&[message.clone()]).unwrap();
        assert!(
            !sentinel.exists(),
            "history validation never expands executable snippets"
        );
        let mut changed = message.clone();
        changed.content = vec![poem_protocol::ContentBlock::Text {
            text: "changed".into(),
        }];
        assert!(authority.validate(&[changed]).is_err());
        let mut changed = message.clone();
        changed.skill_context[0].catalog_revision = "0".repeat(64);
        assert!(authority.validate(&[changed]).is_err());
        let mut summary =
            Message::text(poem_protocol::MessageRole::System, "summary").with_meta(true);
        summary.skill_context = message.skill_context.clone();
        summary.skill_context[0].expanded_content_revision = None;
        authority.validate(&[summary.clone()]).unwrap();
        std::fs::write(
            root.path().join(".poem/settings.local.json"),
            serde_json::json!({"disabledSkills":[name]}).to_string(),
        )
        .unwrap();
        assert!(authority.validate(&[summary]).is_err());
        assert!(!sentinel.exists());
    }
}

impl poem_core::real_loop::QueryContextAuthority for SkillHistoryAuthority {
    fn validate(&self, messages: &[Message]) -> Result<(), poem_core::CoreError> {
        self.check(messages)
            .map_err(|reason| poem_core::CoreError::BackendUnavailable { reason })
    }
}
