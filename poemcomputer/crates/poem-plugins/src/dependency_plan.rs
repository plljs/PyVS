//! Bounded offline solver. A plan never downloads, installs or enables code.
use crate::{
    PluginManifest,
    dependency_graph::{matches_id, resolve},
    manifest::{compare_versions, dependency_version_matches},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CandidateInput {
    pub manifest: Value,
    pub source: String,
    pub sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlanInput {
    pub roots: BTreeMap<String, String>,
    pub candidates: Vec<CandidateInput>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LockedPackage {
    pub id: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub manifest_sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DependencyPlan {
    pub version: u32,
    pub host_version: String,
    pub requires_artifact_verification: bool,
    pub roots: BTreeMap<String, String>,
    pub packages: Vec<LockedPackage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retained: Vec<RetainedPackage>,
    pub optional_diagnostics: BTreeMap<String, Vec<String>>,
    pub plan_sha256: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InstalledCandidateInput {
    pub manifest: Value,
    pub root: String,
    pub content_sha256: String,
    pub receipt_sha256: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RetainedPackage {
    pub id: String,
    pub version: String,
    pub root: String,
    pub manifest_sha256: String,
    pub content_sha256: String,
    pub receipt_sha256: Option<String>,
}
struct Candidate {
    manifest: PluginManifest,
    lock: Option<LockedPackage>,
    retained: Option<RetainedPackage>,
}
type Constraints = BTreeMap<String, Vec<String>>;

/// Preserve legacy JSON locks verbatim. Non-JSON packages carry their actual
/// source document in a bounded, explicitly versioned representation, so no
/// caller-supplied serialization of a parsed manifest can stand in for it.
pub fn manifest_value_for_plan(plugin: &crate::DiscoveredPlugin) -> Result<Value, String> {
    use std::io::Read;
    let file = std::fs::File::open(&plugin.config_path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Plan manifest must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 64 * 1024 {
        return Err("Plan manifest document exceeds 64 KiB".into());
    }
    let document = String::from_utf8(bytes).map_err(|_| "Plan manifest document must be UTF-8")?;
    let value = match plugin.config_format {
        crate::ConfigFormat::Json => serde_json::from_str(&document).map_err(|e| e.to_string())?,
        crate::ConfigFormat::Toml | crate::ConfigFormat::Skill => {
            let format = if plugin.config_format == crate::ConfigFormat::Toml {
                "toml"
            } else {
                "skill"
            };
            serde_json::json!({"poemManifestProjection":{"version":1,"format":format,"id":plugin.manifest.id,"document":document}})
        }
    };
    let manifest = manifest_from_plan_value(&value)?;
    if manifest.id != plugin.manifest.id || manifest.version != plugin.manifest.version {
        return Err(
            "Actual discovered manifest changed while preparing its plan projection".into(),
        );
    }
    if plugin.config_format != crate::ConfigFormat::Json && manifest != plugin.manifest {
        return Err("Actual discovered manifest differs from its plan projection".into());
    }
    if value.to_string().len() > 64 * 1024 {
        return Err("Plan manifest projection exceeds 64 KiB".into());
    }
    Ok(value)
}

/// Decode only the versioned representations emitted above or legacy JSON.
/// Artifact callers must obtain the value from their owned prepared package.
pub fn manifest_from_plan_value(value: &Value) -> Result<PluginManifest, String> {
    if let Some(projection) = value.get("poemManifestProjection") {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Projection {
            version: u32,
            format: String,
            id: String,
            document: String,
        }
        if value.as_object().is_none_or(|object| object.len() != 1) {
            return Err("Manifest projection must be the only envelope field".into());
        }
        let projection: Projection =
            serde_json::from_value(projection.clone()).map_err(|e| e.to_string())?;
        if projection.version != 1 || projection.document.len() > 64 * 1024 {
            return Err("Unsupported or oversized manifest projection".into());
        }
        let manifest = match projection.format.as_str() {
            "toml" => crate::discovery::parse_toml_manifest(&projection.document)
                .map_err(|e| e.to_string())?,
            "skill" => {
                if projection.id.is_empty()
                    || projection.id.contains(['/', '\\'])
                    || projection.id == "."
                    || projection.id == ".."
                {
                    return Err("Standalone skill projection requires a package identity".into());
                }
                crate::package::standalone_skill_manifest(std::path::Path::new(&projection.id))
                    .map_err(|e| e.to_string())?
            }
            _ => return Err("Unsupported manifest projection format".into()),
        };
        if manifest.id != projection.id {
            return Err("Manifest projection identity differs from its actual declaration".into());
        }
        Ok(manifest)
    } else {
        PluginManifest::parse_manifest_text(&value.to_string()).map_err(|e| e.to_string())
    }
}

fn retained_candidate(
    item: &InstalledCandidateInput,
) -> Result<(PluginManifest, RetainedPackage), String> {
    let digest_ok = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    };
    let root = std::path::Path::new(&item.root);
    if !root.is_absolute()
        || root.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
        || item.root.len() > 32768
        || !digest_ok(&item.content_sha256)
        || item
            .receipt_sha256
            .as_deref()
            .is_some_and(|s| !digest_ok(s))
        || item.manifest.to_string().len() > 64 * 1024
    {
        return Err("Invalid retained package root, fingerprint or manifest budget".into());
    }
    let manifest = manifest_from_plan_value(&item.manifest)?;
    manifest.validate().map_err(|e| e.to_string())?;
    let retained = RetainedPackage {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        root: item.root.clone(),
        manifest_sha256: hash(item.manifest.to_string().as_bytes()),
        content_sha256: item.content_sha256.clone(),
        receipt_sha256: item.receipt_sha256.clone(),
    };
    Ok((manifest, retained))
}

/// Byte-aware admission for retained packages. This is separate from manifest
/// graph admission because plain PluginManifest cannot express payload/receipt CAS.
pub fn verify_retained(
    plan: &DependencyPlan,
    actual: &[InstalledCandidateInput],
) -> Result<(), String> {
    if !matches!(plan.version, 1 | 2)
        || plan.version == 1 && !plan.retained.is_empty()
        || plan.retained.len() > 64
        || actual.len() > 4096
    {
        return Err("Invalid retained plan set".into());
    }
    let mut candidates = BTreeMap::new();
    for item in actual {
        let (_, lock) = retained_candidate(item)?;
        if candidates.insert(lock.id.clone(), lock).is_some() {
            return Err("Ambiguous installed retained identity".into());
        }
    }
    let mut seen = BTreeSet::new();
    for expected in &plan.retained {
        if !seen.insert(&expected.id) || candidates.get(&expected.id) != Some(expected) {
            return Err(format!(
                "Retained package changed after planning: {}",
                expected.id
            ));
        }
    }
    Ok(())
}

/// Admission for the complete proposed store after artifact preparation. This
/// verifies manifest locks and installed consumers, not artifact signatures or
/// the store CAS. Callers must still verify archive bytes and commit atomically.
pub fn verify_manifest_set(
    plan: &DependencyPlan,
    prepared: &[Value],
    installed: &[PluginManifest],
    host: &str,
) -> Result<Vec<String>, String> {
    if !matches!(plan.version, 1 | 2)
        || plan.version == 1 && !plan.retained.is_empty()
        || plan.retained.len() > 64
        || plan.host_version != host
        || !plan.requires_artifact_verification
    {
        return Err("Plan format, host version or verification requirement changed".into());
    }
    if plan.roots.is_empty()
        || plan.roots.len() > 64
        || plan.packages.is_empty()
        || plan.packages.len() + plan.retained.len() > 64
        || prepared.len() != plan.packages.len()
        || installed.len() > 4096
    {
        return Err("Plan manifest set exceeds its budget or is incomplete".into());
    }
    let mut unsigned = serde_json::to_value(plan).map_err(|error| error.to_string())?;
    unsigned["planSha256"] = Value::String(String::new());
    if crate::task_ledger::request_hash(&unsigned)? != plan.plan_sha256 {
        return Err("Plan digest mismatch".into());
    }
    let mut replacement = BTreeMap::new();
    for (lock, value) in plan.packages.iter().zip(prepared) {
        let text = value.to_string();
        if text.len() > 64 * 1024 || hash(text.as_bytes()) != lock.manifest_sha256 {
            return Err(format!(
                "Prepared manifest differs from locked plan: {}",
                lock.id
            ));
        }
        let manifest = manifest_from_plan_value(value)?;
        manifest.validate().map_err(|error| error.to_string())?;
        if manifest.id != lock.id
            || manifest.version != lock.version
            || replacement.insert(manifest.id.clone(), manifest).is_some()
        {
            return Err("Prepared manifest identity/version is duplicated or changed".into());
        }
    }
    let mut final_set = BTreeMap::new();
    for manifest in installed {
        if final_set.insert(manifest.id.clone(), manifest).is_some() {
            return Err("Installed plugin identity is ambiguous".into());
        }
    }
    let mut retained_ids = BTreeSet::new();
    for retained in &plan.retained {
        if !retained_ids.insert(retained.id.clone())
            || replacement.contains_key(&retained.id)
            || final_set
                .get(&retained.id)
                .is_none_or(|manifest| manifest.version != retained.version)
            || plan.roots.keys().any(|root| matches_id(&retained.id, root))
        {
            return Err("Retained plugin is missing, changed, duplicated or conflicts with an explicit root".into());
        }
    }
    for (id, manifest) in &replacement {
        final_set.insert(id.clone(), manifest);
    }
    for (root, range) in &plan.roots {
        if plan.version == 2
            && !replacement
                .values()
                .any(|manifest| matches_id(&manifest.id, root))
        {
            return Err(format!(
                "Explicit root {root} requires a prepared installation candidate"
            ));
        }
        let matches = final_set
            .values()
            .filter(|manifest| matches_id(&manifest.id, root))
            .collect::<Vec<_>>();
        if matches.len() != 1
            || !dependency_version_matches(&matches[0].version, range)
                .map_err(|error| error.to_string())?
        {
            return Err(format!("Final store does not satisfy root {root}"));
        }
    }
    if plan.version == 2 {
        for manifest in final_set.values().filter(|manifest| {
            replacement.contains_key(&manifest.id) || retained_ids.contains(&manifest.id)
        }) {
            for dependency in manifest
                .dependency_refs
                .iter()
                .chain(manifest.dependencies.keys())
            {
                let targets = final_set
                    .values()
                    .filter(|target| matches_id(&target.id, dependency))
                    .collect::<Vec<_>>();
                if targets.len() != 1
                    || !replacement.contains_key(&targets[0].id)
                        && !retained_ids.contains(&targets[0].id)
                {
                    return Err(format!(
                        "Dependency {dependency} is missing an exact retained or replacement lock"
                    ));
                }
            }
        }
    }
    let manifests = final_set.into_values().collect::<Vec<_>>();
    let graph = resolve(&manifests, None, host);
    if !graph.blocked.is_empty() {
        return Err(format!(
            "Final plugin store would be invalid: {:?}",
            graph.blocked
        ));
    }
    Ok(graph.order)
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn identity(request: &str, candidates: &[Candidate]) -> Result<String, String> {
    let ids: BTreeSet<_> = candidates
        .iter()
        .filter(|c| matches_id(&c.manifest.id, request))
        .map(|c| c.manifest.id.clone())
        .collect();
    if ids.len() != 1 {
        return Err(format!(
            "Dependency {request} requires one exact source identity, found {}; qualify marketplace identity when ambiguous",
            ids.len()
        ));
    }
    Ok(ids.into_iter().next().unwrap())
}
fn add(
    constraints: &mut Constraints,
    request: &str,
    range: &str,
    candidates: &[Candidate],
) -> Result<(), String> {
    if request.len() > 512 || range.len() > 512 {
        return Err("Dependency identity or range exceeds 512 bytes".into());
    }
    crate::manifest::validate_dependency_ref(request).map_err(|e| e.to_string())?;
    // Validate even when no candidate exists; invalid input cannot become a silent missing dependency.
    dependency_version_matches("0.0.0", range).map_err(|e| e.to_string())?;
    let id = identity(request, candidates)?;
    let ranges = constraints.entry(id).or_default();
    if !ranges.iter().any(|existing| existing == range) {
        ranges.push(range.into());
    }
    Ok(())
}
fn search(
    candidates: &[Candidate],
    constraints: Constraints,
    selected: BTreeMap<String, usize>,
    host: &str,
    budget: &mut usize,
    roots: &BTreeSet<String>,
    installed: &[PluginManifest],
) -> Result<Option<BTreeMap<String, usize>>, String> {
    if *budget == 0 {
        return Err(
            "Dependency solver search budget exhausted; narrow the catalog or pin root versions"
                .into(),
        );
    }
    *budget -= 1;
    for (id, index) in &selected {
        if constraints[id].iter().any(|range| {
            !dependency_version_matches(&candidates[*index].manifest.version, range)
                .unwrap_or(false)
        }) {
            return Ok(None);
        }
    }
    if constraints.len() > 64 {
        return Ok(None);
    }
    let Some((id, ranges)) = constraints
        .iter()
        .find(|(id, _)| !selected.contains_key(*id))
    else {
        let mut all: BTreeMap<_, _> = installed
            .iter()
            .map(|manifest| (manifest.id.clone(), manifest))
            .collect();
        for index in selected.values() {
            all.insert(
                candidates[*index].manifest.id.clone(),
                &candidates[*index].manifest,
            );
        }
        let manifests: Vec<_> = all.into_values().collect();
        return Ok(resolve(&manifests, None, host)
            .blocked
            .is_empty()
            .then_some(selected));
    };
    let mut choices: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.manifest.id == *id
                && (!roots.contains(id) || c.retained.is_none())
                && c.manifest.validate_host_compatibility(host).is_ok()
                && ranges
                    .iter()
                    .all(|r| dependency_version_matches(&c.manifest.version, r).unwrap_or(false))
        })
        .map(|(i, _)| i)
        .collect();
    choices.sort_by(|a, b| {
        candidates[*b]
            .retained
            .is_some()
            .cmp(&candidates[*a].retained.is_some())
            .then_with(|| {
                compare_versions(
                    &candidates[*b].manifest.version,
                    &candidates[*a].manifest.version,
                )
            })
    });
    for index in choices {
        let manifest = &candidates[index].manifest;
        let mut next = constraints.clone();
        let mut valid = true;
        for dependency in manifest
            .dependency_refs
            .iter()
            .chain(manifest.dependencies.keys())
        {
            let range = manifest
                .dependencies
                .get(dependency)
                .map(String::as_str)
                .unwrap_or("*");
            if add(&mut next, dependency, range, candidates).is_err() {
                valid = false;
                break;
            }
        }
        if !valid {
            continue;
        }
        let mut chosen = selected.clone();
        chosen.insert(id.clone(), index);
        if let Some(solution) = search(candidates, next, chosen, host, budget, roots, installed)? {
            return Ok(Some(solution));
        }
    }
    Ok(None)
}
pub fn plan(input: PlanInput, host: &str) -> Result<DependencyPlan, String> {
    plan_internal(input, Vec::new(), host, false)
}
/// Installed choices are retained dependencies, never synthetic install sources.
/// Callers capture these inputs from real discovery and payload/receipt bytes.
pub fn plan_with_installed(
    input: PlanInput,
    installed: Vec<InstalledCandidateInput>,
    host: &str,
) -> Result<DependencyPlan, String> {
    plan_internal(input, installed, host, true)
}
fn plan_internal(
    input: PlanInput,
    installed: Vec<InstalledCandidateInput>,
    host: &str,
    with_installed: bool,
) -> Result<DependencyPlan, String> {
    crate::manifest::parse_plugin_version(host).map_err(|e| e.to_string())?;
    if input.roots.is_empty() || input.roots.len() > 64 || input.candidates.len() > 256 {
        return Err("Plan requires 1–64 roots and at most 256 candidates".into());
    }
    let mut candidates = vec![];
    let mut seen = BTreeSet::new();
    let mut manifest_bytes = 0usize;
    for c in input.candidates {
        if c.source.is_empty()
            || c.source.len() > 2048
            || c.source.chars().any(char::is_control)
            || c.sha256.len() != 64
            || !c.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Each candidate needs a bounded source and exact SHA-256".into());
        }
        let manifest_json = c.manifest.to_string();
        manifest_bytes = manifest_bytes.saturating_add(manifest_json.len());
        if manifest_json.len() > 64 * 1024 || manifest_bytes > 2 * 1024 * 1024 {
            return Err("Candidate manifests exceed planning budget".into());
        }
        let manifest = manifest_from_plan_value(&c.manifest)?;
        manifest.validate().map_err(|e| e.to_string())?;
        let normalized = crate::manifest::parse_plugin_version(&manifest.version)
            .map_err(|e| e.to_string())?
            .to_string();
        if !seen.insert((
            manifest.id.clone(),
            normalized.split('+').next().unwrap().to_owned(),
        )) {
            return Err(format!(
                "Duplicate candidate {}@{}; choose one locked source and platform build",
                manifest.id, manifest.version
            ));
        }
        let lock = LockedPackage {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            source: c.source,
            sha256: c.sha256.to_ascii_lowercase(),
            manifest_sha256: hash(manifest_json.as_bytes()),
        };
        candidates.push(Candidate {
            manifest,
            lock: Some(lock),
            retained: None,
        });
    }
    if installed.len() > 4096 {
        return Err("Installed planning set exceeds 4096 identities".into());
    }
    let mut installed_manifests = Vec::new();
    let mut installed_ids = BTreeSet::new();
    let mut installed_bytes = 0usize;
    for item in installed {
        let (manifest, retained) = retained_candidate(&item)?;
        installed_bytes = installed_bytes.saturating_add(item.manifest.to_string().len());
        if installed_bytes > 16 * 1024 * 1024 || !installed_ids.insert(manifest.id.clone()) {
            return Err(
                "Installed planning manifests exceed budget or duplicate an identity".into(),
            );
        }
        installed_manifests.push(manifest.clone());
        candidates.push(Candidate {
            manifest,
            lock: None,
            retained: Some(retained),
        });
    }
    let mut constraints = Constraints::new();
    for (id, range) in &input.roots {
        add(&mut constraints, id, range, &candidates)?;
    }
    let roots = constraints.keys().cloned().collect();
    let selected=search(&candidates,constraints,BTreeMap::new(),host,&mut 10_000,&roots,&installed_manifests)?.ok_or("No compatible dependency solution within 64 identities; check required ranges, source identities, host requirements and cycles")?;
    let manifests: Vec<_> = selected
        .values()
        .map(|index| &candidates[*index].manifest)
        .collect();
    let graph = resolve(&manifests, None, host);
    let packages = graph
        .order
        .iter()
        .filter_map(|id| candidates[selected[id]].lock.clone())
        .collect::<Vec<_>>();
    let retained = graph
        .order
        .iter()
        .filter_map(|id| candidates[selected[id]].retained.clone())
        .collect();
    if packages.is_empty() {
        return Err("Explicit roots require at least one supplied installation candidate".into());
    }
    let mut plan = DependencyPlan {
        version: if with_installed { 2 } else { 1 },
        host_version: host.into(),
        requires_artifact_verification: true,
        roots: input.roots,
        packages,
        retained,
        optional_diagnostics: graph.optional_diagnostics,
        plan_sha256: String::new(),
    };
    plan.plan_sha256 =
        crate::task_ledger::request_hash(&serde_json::to_value(&plan).map_err(|e| e.to_string())?)?;
    Ok(plan)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_toml_and_skill_projections_round_trip_and_bind_documents() {
        let root = tempfile::tempdir().unwrap();
        let toml = root.path().join("toml-source");
        std::fs::create_dir(&toml).unwrap();
        std::fs::write(toml.join("plugin.toml"), "id = \"toml-package\"\nversion = \"1.2.0\"\nentry = \"index.js\"\n[dependencies]\nhelper = \"^1.0.0\"\n").unwrap();
        std::fs::write(toml.join("index.js"), "export {};").unwrap();
        let skill = root.path().join("plain-skill");
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: Friendly title\n---\nActual skill instructions.\n",
        )
        .unwrap();
        for directory in [&toml, &skill] {
            let actual = crate::PluginDiscovery::discover_plugin_dir(directory).unwrap();
            let projection = manifest_value_for_plan(&actual).unwrap();
            assert_eq!(
                manifest_from_plan_value(&projection).unwrap(),
                actual.manifest
            );
            let first_digest = hash(projection.to_string().as_bytes());
            let mut document = std::fs::read_to_string(&actual.config_path).unwrap();
            document.push_str("\n");
            std::fs::write(&actual.config_path, document).unwrap();
            let reread = crate::PluginDiscovery::discover_plugin_dir(directory).unwrap();
            assert_ne!(
                hash(
                    manifest_value_for_plan(&reread)
                        .unwrap()
                        .to_string()
                        .as_bytes()
                ),
                first_digest
            );
        }
    }
    #[test]
    fn skill_plan_projection_is_admitted_and_changed_actual_text_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let skill = root.path().join("planned-skill");
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Real instructions\n").unwrap();
        let actual = crate::PluginDiscovery::discover_plugin_dir(&skill).unwrap();
        let projection = manifest_value_for_plan(&actual).unwrap();
        let plan = plan(
            PlanInput {
                roots: BTreeMap::from([("planned-skill".into(), "*".into())]),
                candidates: vec![CandidateInput {
                    manifest: projection.clone(),
                    source: skill.display().to_string(),
                    sha256: "a".repeat(64),
                }],
            },
            "1.5.0",
        )
        .unwrap();
        assert_eq!(
            verify_manifest_set(&plan, &[projection], &[], "1.5.0").unwrap(),
            vec!["planned-skill"]
        );
        std::fs::write(skill.join("SKILL.md"), "# Changed instructions\n").unwrap();
        assert!(
            verify_manifest_set(
                &plan,
                &[manifest_value_for_plan(&actual).unwrap()],
                &[],
                "1.5.0"
            )
            .is_err()
        );
    }
    fn candidate(name: &str, version: &str, deps: Value) -> Value {
        let deps: Vec<_> = deps
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, version)| serde_json::json!({"name":name,"version":version}))
            .collect();
        serde_json::json!({"manifest":{"name":name,"version":version,"dependencies":deps},"source":format!("https://example.invalid/{name}/{version}"),"sha256":"a".repeat(64)})
    }
    #[test]
    fn installed_dependencies_are_preferred_but_explicit_roots_use_real_candidates() {
        let root = tempfile::tempdir().unwrap();
        let app = candidate("app", "1.0.0", serde_json::json!({"core":"^1.0.0"}));
        let core = candidate("core", "1.0.0", serde_json::json!({}));
        let installed = [app.clone(), core]
            .into_iter()
            .map(|candidate| InstalledCandidateInput {
                root: root
                    .path()
                    .join(candidate["manifest"]["name"].as_str().unwrap())
                    .display()
                    .to_string(),
                manifest: candidate["manifest"].clone(),
                content_sha256: "b".repeat(64),
                receipt_sha256: Some("c".repeat(64)),
            })
            .collect::<Vec<_>>();
        let result=plan_with_installed(serde_json::from_value(serde_json::json!({"roots":{"app":"=1.0.0"},"candidates":[app,candidate("core","1.9.0",serde_json::json!({}))]})).unwrap(),installed.clone(),"1.5.0").unwrap();
        assert_eq!(
            result
                .packages
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["app"]
        );
        assert_eq!(result.retained[0].id, "core");
        assert_eq!(result.retained[0].version, "1.0.0");
        verify_retained(&result, &installed).unwrap();
        let mut changed = installed;
        changed[1].receipt_sha256 = None;
        assert!(verify_retained(&result, &changed).is_err());
        let no_candidate = PlanInput {
            roots: BTreeMap::from([("app".into(), "=1.0.0".into())]),
            candidates: vec![],
        };
        assert!(plan_with_installed(no_candidate, changed, "1.5.0").is_err());
    }
    #[test]
    fn final_manifest_admission_rejects_broken_installed_consumers_and_changed_locks() {
        let core = candidate("core", "2.0.0", serde_json::json!({}));
        let mut plan = plan(
            serde_json::from_value(
                serde_json::json!({"roots":{"core":"^2.0.0"},"candidates":[core.clone()]}),
            )
            .unwrap(),
            "1.5.0",
        )
        .unwrap();
        let prepared = vec![core["manifest"].clone()];
        let consumer = PluginManifest::parse_manifest_text(
            &candidate("consumer", "1.0.0", serde_json::json!({"core":"^1.0.0"}))["manifest"]
                .to_string(),
        )
        .unwrap();
        assert!(
            verify_manifest_set(&plan, &prepared, &[consumer], "1.5.0")
                .unwrap_err()
                .contains("consumer")
        );
        let compatible = PluginManifest::parse_manifest_text(
            &candidate("consumer", "1.0.0", serde_json::json!({"core":"^2.0.0"}))["manifest"]
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            verify_manifest_set(&plan, &prepared, &[compatible], "1.5.0").unwrap(),
            vec!["core", "consumer"]
        );
        let mut changed = prepared.clone();
        changed[0]["description"] = Value::String("replaced after planning".into());
        assert!(verify_manifest_set(&plan, &changed, &[], "1.5.0").is_err());
        plan.packages[0].source = "changed source".into();
        assert!(
            verify_manifest_set(&plan, &prepared, &[], "1.5.0")
                .unwrap_err()
                .contains("digest")
        );
    }
    #[test]
    fn solver_backtracks_and_locks_dependency_order_without_optional_installs() {
        let input = serde_json::json!({"roots":{"app":"*","core":"^1.0.0"},"candidates":[candidate("app","2.0.0",serde_json::json!({"core":"^2.0.0"})),candidate("app","1.0.0",serde_json::json!({"core":"^1.0.0"})),candidate("core","1.2.0",serde_json::json!({})),candidate("core","2.0.0",serde_json::json!({}))]});
        let result = plan(serde_json::from_value(input).unwrap(), "1.5.0").unwrap();
        assert_eq!(
            result
                .packages
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["core", "app"]
        );
        assert_eq!(result.packages[1].version, "1.0.0");
        assert_eq!(result.plan_sha256.len(), 64);
    }
    #[test]
    fn conflicting_sources_and_cycles_do_not_generate_a_plan() {
        let a = candidate("app", "1.0.0", serde_json::json!({"core":"*"}));
        let b = candidate("core", "1.0.0", serde_json::json!({"app":"*"}));
        assert!(
            plan(
                serde_json::from_value(
                    serde_json::json!({"roots":{"app":"*"},"candidates":[a.clone(),b]})
                )
                .unwrap(),
                "1.5.0"
            )
            .is_err()
        );
        assert!(
            plan(
                serde_json::from_value(
                    serde_json::json!({"roots":{"app":"*"},"candidates":[a.clone(),a]})
                )
                .unwrap(),
                "1.5.0"
            )
            .is_err()
        );
    }
    #[test]
    fn oversized_candidate_branch_does_not_hide_a_smaller_solution() {
        let dependencies: serde_json::Map<String, Value> = (0..64)
            .map(|i| (format!("helper-{i}"), Value::String("*".into())))
            .collect();
        let mut candidates = vec![
            candidate("app", "2.0.0", Value::Object(dependencies)),
            candidate("app", "1.0.0", serde_json::json!({})),
        ];
        candidates.extend(
            (0..64).map(|i| candidate(&format!("helper-{i}"), "1.0.0", serde_json::json!({}))),
        );
        let result = plan(
            serde_json::from_value(
                serde_json::json!({"roots":{"app":"*"},"candidates":candidates}),
            )
            .unwrap(),
            "1.5.0",
        )
        .unwrap();
        assert_eq!(result.packages.len(), 1);
        assert_eq!(result.packages[0].version, "1.0.0");
    }
}
