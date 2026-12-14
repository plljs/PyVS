//! Read-only candidates derived from actual local packages, never caller manifests.
use super::*;
use poem_i18n::t;

pub(super) fn inspect_source(path: &Path) -> Result<String, CliError> {
    let source = super::plan_apply::checked_path(path)?;
    let (manifest, sha256, kind) = if source.is_dir() {
        super::plan_apply::check_tree(&source)?;
        let before = fingerprint_tree(&source)?;
        let plugin = load_plugin_source(&source)?;
        let manifest = poem_plugins::dependency_plan::manifest_value_for_plan(&plugin)
            .map_err(|reason| plugin_load_error("<plan-source>", reason))?;
        super::plan_apply::check_tree(&source)?;
        if fingerprint_tree(&source)? != before {
            return Err(plugin_load_error(
                "<plan-source>",
                t("cli.pluginPlanSource.sourceChangedWhileReading"),
            ));
        }
        (manifest, before, "directory")
    } else {
        if !source.is_file()
            || !source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(poem_plugins::pvix::PVIX_EXTENSION))
        {
            return Err(plugin_load_error(
                "<plan-source>",
                t("cli.pluginPlanSource.expectedDirOrPvix"),
            ));
        }
        let archive = poem_plugins::source_policy::checked_archive_copy(&source)
            .map_err(|reason| plugin_load_error("<plan-source>", reason))?;
        let sha256 = archive_digest(archive.path())?;
        let payload = tempfile::tempdir()
            .map_err(|error| file_error(&source, "create read-only inspection staging", error))?;
        let metadata = poem_plugins::pvix::extract_archive(archive.path(), payload.path())
            .map_err(|error| plugin_load_error("<plan-source>", error.to_string()))?;
        let mut plugin = load_plugin_source(payload.path())?;
        if plugin.config_format == poem_plugins::ConfigFormat::Skill {
            validated_target_name(&metadata.id)?;
            plugin.manifest.id = metadata.id;
        }
        let manifest = poem_plugins::dependency_plan::manifest_value_for_plan(&plugin)
            .map_err(|reason| plugin_load_error("<plan-source>", reason))?;
        (manifest, sha256, "local_archive")
    };
    let path = source.display().to_string();
    serde_json::to_string_pretty(&serde_json::json!({
        "candidate":{"manifest":manifest,"source":path,"sha256":sha256},
        "prepared":{"source":{"kind":kind,"path":path}},
        "artifactVerificationComplete":false,
        "installationPerformed":false
    }))
    .map_err(|error| plugin_load_error("<plan-source>", error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_candidates_for_all_formats_apply_with_the_locked_identity() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        for format in ["json", "toml", "skill"] {
            let source = temp.path().join(format!("source-{format}"));
            fs::create_dir(&source).unwrap();
            match format {
                "json"=>{fs::write(source.join("plugin.json"),r#"{"id":"archive-json","version":"1.0.0","entry":"index.js"}"#).unwrap();fs::write(source.join("index.js"),"export {};").unwrap();},
                "toml"=>{fs::write(source.join("plugin.toml"),"id = \"archive-toml\"\nversion = \"1.0.0\"\nentry = \"index.js\"\n").unwrap();fs::write(source.join("index.js"),"export {};").unwrap();},
                _=>fs::write(source.join("SKILL.md"),"---\nname: example\ndescription: Test instructions\n---\nUse the actual skill body.\n").unwrap(),
            }
            let archive = temp.path().join(format!("{format}.pvix"));
            package_plugin(&source, Some(&archive)).unwrap();
            let value: Value = serde_json::from_str(&inspect_source(&archive).unwrap()).unwrap();
            assert_eq!(value["prepared"]["source"]["kind"], "local_archive");
            let id = poem_plugins::dependency_plan::manifest_from_plan_value(
                &value["candidate"]["manifest"],
            )
            .unwrap()
            .id;
            let mut roots = std::collections::BTreeMap::new();
            roots.insert(id.clone(), "*".to_owned());
            let plan = poem_plugins::dependency_plan::plan(
                poem_plugins::dependency_plan::PlanInput {
                    roots,
                    candidates: vec![serde_json::from_value(value["candidate"].clone()).unwrap()],
                },
                plugin_host_version(),
            )
            .unwrap();
            let input = temp.path().join(format!("apply-{format}.json"));
            fs::write(
                &input,
                serde_json::json!({"plan":plan,"prepared":[value["prepared"].clone()]}).to_string(),
            )
            .unwrap();
            let store = temp.path().join(format!("store-{format}"));
            let settings = temp.path().join(".poemrc.json");
            fs::write(&settings, "{}").unwrap();
            let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::new(
                Default::default(),
                vec![settings],
            ))
            .with_workspace_root(temp.path());
            context
                .config
                .insert("plugins.dir".into(), store.display().to_string());
            assert!(!store.exists());
            render_plugin(
                &mut context,
                &["apply-plan".into(), input.display().to_string()],
            )
            .unwrap();
            let committed = PluginDiscovery::discover_plugin_dir(&store.join(&id)).unwrap();
            assert_eq!(committed.manifest.id, id);
            assert_eq!(
                poem_plugins::dependency_plan::manifest_value_for_plan(&committed).unwrap(),
                value["candidate"]["manifest"]
            );
        }
    }
    #[test]
    fn planning_candidate_reads_real_manifest_without_allocating_managed_store() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("plugin.json"),
            r#"{"id":"planned","version":"1.0.0","entry":"index.js"}"#,
        )
        .unwrap();
        fs::write(source.join("index.js"), "export default {};").unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::new(
            Default::default(),
            Vec::new(),
        ))
        .with_workspace_root(temp.path());
        let store = temp.path().join("not-created");
        context
            .config
            .insert("plugins.dir".into(), store.display().to_string());
        let output = render_plugin(
            &mut context,
            &["plan-source".into(), source.display().to_string()],
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert!(!store.exists());
        assert_eq!(value["candidate"]["manifest"]["id"], "planned");
        assert_eq!(value["installationPerformed"], false);
        let plan=poem_plugins::dependency_plan::plan(serde_json::from_value(serde_json::json!({"roots":{"planned":"*"},"candidates":[value["candidate"].clone()]})).unwrap(),plugin_host_version()).unwrap();
        assert_eq!(plan.packages[0].id, "planned");
        fs::write(source.join("index.js"), "changed").unwrap();
        let next: Value = serde_json::from_str(&inspect_source(&source).unwrap()).unwrap();
        assert_ne!(next["candidate"]["sha256"], value["candidate"]["sha256"]);
    }
}
