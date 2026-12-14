//! Authority for cached plugin prompts, without retaining a controller or CLI context.
use crate::mcp_runtime_controller::source_guard::{self, SourceGuard};
use poem_i18n::t;
use poem_skills::{Skill, SkillCatalog, SkillError};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
#[path = "skill_enable_guard.rs"]
mod enable_guard;

struct Binding {
    root: PathBuf,
    revision: Option<String>,
    source: Option<String>,
    guard: Option<Arc<SourceGuard>>,
}
pub(crate) struct CatalogAuthority {
    bindings: BTreeMap<String, Result<Binding, String>>,
    mcp: BTreeMap<String, Arc<dyn poem_mcp::McpProvider>>,
    enabled: Result<enable_guard::SkillEnableGuard, String>,
}
fn revision(root: &std::path::Path) -> Result<Option<String>, String> {
    poem_plugins::install_receipt::read(root)?
        .map(|receipt| {
            serde_json::to_vec(&receipt)
                .map(|bytes| poem_plugins::install_receipt::digest(&bytes))
                .map_err(|_| t("cli.skillSourceGuard.unableReadCache"))
        })
        .transpose()
}
impl CatalogAuthority {
    pub(crate) fn with_mcp_providers(
        mut self,
        providers: impl IntoIterator<Item = (String, Arc<dyn poem_mcp::McpProvider>)>,
    ) -> Self {
        self.mcp.extend(providers);
        self
    }
    pub(crate) fn capture(context: &crate::CliContext, catalog: &SkillCatalog) -> Self {
        let mut bindings = BTreeMap::new();
        let mut source_guards = BTreeMap::new();
        for skill in catalog.skills.iter().chain(&catalog.conditional_skills) {
            let Some(metadata) = &skill.plugin else {
                continue;
            };
            let binding = (|| {
                let root = PathBuf::from(&metadata.root);
                if revision(&root)? != metadata.source_revision {
                    return Err(t("cli.skillSourceGuard.cachedPromptOtherVersion"));
                }
                let source = metadata
                    .source
                    .clone()
                    .ok_or_else(|| t("cli.skillSourceGuard.promptNoSource"))?;
                // One package may expose many skills. Share its immutable lease
                // instead of rehashing the whole package for each prompt.
                let guard = source_guards
                    .entry(source.clone())
                    .or_insert_with(|| {
                        source_guard::capture(context, &format!("plugin:{source}:skill"))
                    })
                    .clone()?;
                if revision(&root)? != metadata.source_revision {
                    return Err(t("cli.skillSourceGuard.changedWhileAuthorizing"));
                }
                Ok(Binding {
                    root,
                    revision: metadata.source_revision.clone(),
                    source: metadata.source.clone(),
                    guard,
                })
            })();
            if bindings.contains_key(&skill.name) {
                bindings.insert(
                    skill.name.clone(),
                    Err(t("cli.skillSourceGuard.ambiguousIdentity")),
                );
            } else {
                bindings.insert(skill.name.clone(), binding);
            }
        }
        let mcp = context
            .mcp_runtime
            .lock()
            .map(|controller| controller.active_provider_leases())
            .unwrap_or_default();
        Self {
            bindings,
            mcp,
            enabled: enable_guard::SkillEnableGuard::capture(context),
        }
    }
}
impl poem_tools::SkillInvocationAuthorizer for CatalogAuthority {
    fn check(&self, skill: &Skill) -> Result<(), SkillError> {
        self.enabled
            .as_ref()
            .map_err(|reason| SkillError::InvalidInput {
                reason: reason.clone(),
            })?
            .check(&skill.name)
            .map_err(|reason| SkillError::InvalidInput { reason })?;
        if skill.loaded_from == poem_skills::SkillLoadedFrom::Mcp {
            let check = || -> Result<(), String> {
                let source = skill
                    .mcp_source
                    .as_ref()
                    .ok_or_else(|| t("cli.skillSourceGuard.mcpNoLiveBinding"))?;
                let provider = self
                    .mcp
                    .get(&source.server_name)
                    .ok_or_else(|| t("cli.skillSourceGuard.mcpNoLongerConnected"))?;
                let token = provider
                    .cached_content_authority()
                    .map_err(|_| t("cli.skillSourceGuard.mcpAuthChanged"))?;
                if token.as_ref() != Some(&source.lease_token) {
                    return Err(t("cli.skillSourceGuard.mcpOtherConnection"));
                }
                Ok(())
            };
            check().map_err(|reason| SkillError::InvalidInput { reason })?;
        }
        let Some(metadata) = &skill.plugin else {
            return Ok(());
        };
        if let Some(binding) = &metadata.runtime_command_binding {
            crate::plugin_commands::check_binding(binding, std::path::Path::new(&metadata.root))
                .map_err(|reason| SkillError::InvalidInput { reason })?;
        }
        let check = || -> Result<(), String> {
            let binding = self
                .bindings
                .get(&skill.name)
                .ok_or_else(|| t("cli.skillSourceGuard.notAuthorizedInCatalog"))?
                .as_ref()
                .map_err(Clone::clone)?;
            if PathBuf::from(&metadata.root) != binding.root
                || metadata.source != binding.source
                || metadata.source_revision != binding.revision
                || revision(&binding.root)? != binding.revision
            {
                return Err(t("cli.skillSourceGuard.pluginSourceChanged"));
            }
            if let Some(guard) = &binding.guard {
                guard.check()?;
            }
            Ok(())
        };
        check().map_err(|reason| SkillError::InvalidInput { reason })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_tools::SkillInvocationAuthorizer;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Lease(AtomicUsize);
    impl poem_mcp::McpProvider for Lease {
        fn cached_content_authority(&self) -> Result<Option<String>, poem_mcp::McpError> {
            Ok(Some(self.0.load(Ordering::SeqCst).to_string()))
        }
        fn call_tool(&self, _: &str, _: &str) -> Result<String, poem_mcp::McpError> {
            panic!("authority check must not dispatch")
        }
        fn read_resource(&self, _: &str) -> Result<String, poem_mcp::McpError> {
            panic!("authority check must not read resources")
        }
        fn get_prompt(&self, _: &str) -> Result<String, poem_mcp::McpError> {
            panic!("authority check must not get prompts")
        }
    }
    #[test]
    fn cached_mcp_skill_requires_original_live_lease_without_rpc() {
        let provider = Arc::new(Lease(AtomicUsize::new(1)));
        let authority = CatalogAuthority {
            bindings: BTreeMap::new(),
            mcp: BTreeMap::from([(
                "docs".into(),
                provider.clone() as Arc<dyn poem_mcp::McpProvider>,
            )]),
            enabled: Ok(enable_guard::SkillEnableGuard::empty_fixture()),
        };
        let mut skill = Skill::new("docs:review", "review", vec![], "private cached body").unwrap();
        skill.loaded_from = poem_skills::SkillLoadedFrom::Mcp;
        assert!(authority.check(&skill).is_err());
        skill.mcp_source = Some(poem_skills::SkillMcpSource {
            server_name: "docs".into(),
            lease_token: "1".into(),
        });
        authority.check(&skill).unwrap();
        provider.0.store(2, Ordering::SeqCst);
        assert!(authority.check(&skill).is_err());
    }
}
