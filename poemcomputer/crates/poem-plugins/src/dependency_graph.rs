//! One dependency admission algorithm for package mutation and execution.
use crate::manifest::{PluginManifest, dependency_version_matches, parse_plugin_identifier};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct DependencyGraph {
    /// Dependencies precede consumers. Blocked packages never appear here.
    pub order: Vec<String>,
    pub blocked: BTreeMap<String, String>,
    /// Degraded optional integrations; never promoted to hard admission failures.
    pub optional_diagnostics: BTreeMap<String, Vec<String>>,
}

pub fn matches_id(actual: &str, requested: &str) -> bool {
    let actual = parse_plugin_identifier(actual);
    let requested = parse_plugin_identifier(requested);
    actual.name == requested.name
        && (requested.marketplace.is_none() || actual.marketplace == requested.marketplace)
}

/// Retire both required and optional integrations when a provider is replaced.
/// Include transitive consumers and keep unrelated plugin sessions alive.
pub fn affected_consumers(
    manifests: &[&PluginManifest],
    changed: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut affected = changed.clone();
    loop {
        let added = manifests
            .iter()
            .filter(|manifest| !affected.contains(&manifest.id))
            .filter(|manifest| {
                manifest
                    .dependency_refs
                    .iter()
                    .chain(manifest.dependencies.keys())
                    .chain(manifest.optional_dependencies.keys())
                    .any(|dependency| affected.iter().any(|id| matches_id(id, dependency)))
            })
            .map(|manifest| manifest.id.clone())
            .collect::<Vec<_>>();
        if added.is_empty() {
            return affected;
        }
        affected.extend(added);
    }
}

#[test]
fn retirement_covers_transitive_and_optional_consumers_only() {
    let base =
        PluginManifest::parse_manifest_text(r#"{"name":"base@market","version":"1.0.0"}"#).unwrap();
    let direct = PluginManifest::parse_manifest_text(
        r#"{"name":"direct","version":"1.0.0","dependencies":["base"]}"#,
    )
    .unwrap();
    let transitive = PluginManifest::parse_manifest_text(
        r#"{"name":"transitive","version":"1.0.0","dependencies":["direct"]}"#,
    )
    .unwrap();
    let mut optional =
        PluginManifest::parse_manifest_text(r#"{"name":"optional","version":"1.0.0"}"#).unwrap();
    optional
        .optional_dependencies
        .insert("base@market".into(), "*".into());
    let other =
        PluginManifest::parse_manifest_text(r#"{"name":"other","version":"1.0.0"}"#).unwrap();
    assert_eq!(
        affected_consumers(
            &[&base, &direct, &transitive, &optional, &other],
            &BTreeSet::from([base.id.clone()])
        ),
        BTreeSet::from([
            base.id.clone(),
            direct.id.clone(),
            transitive.id.clone(),
            optional.id.clone()
        ])
    );
}

/// `enabled=None` checks installed packages; `Some` also enforces activation.
/// No plugin code executes and no dependencies are silently installed/enabled.
pub fn resolve(
    manifests: &[&PluginManifest],
    enabled: Option<&BTreeSet<String>>,
    host: &str,
) -> DependencyGraph {
    let mut result = DependencyGraph::default();
    let mut edges = BTreeMap::<String, BTreeSet<String>>::new();
    for manifest in manifests {
        let id = &manifest.id;
        if edges.insert(id.clone(), BTreeSet::new()).is_some() {
            result
                .blocked
                .insert(id.clone(), "duplicate plugin identity".into());
        }
        if let Err(error) = manifest.validate_host_compatibility(host) {
            result.blocked.insert(id.clone(), error.to_string());
        }
        if enabled.is_some_and(|enabled| !enabled.contains(id)) {
            result
                .blocked
                .insert(id.clone(), "plugin is disabled".into());
        }
        let refs: BTreeSet<_> = manifest
            .dependency_refs
            .iter()
            .chain(manifest.dependencies.keys())
            .collect();
        for dependency in refs {
            let candidates: Vec<_> = manifests
                .iter()
                .filter(|candidate| matches_id(&candidate.id, dependency))
                .collect();
            if candidates.len() != 1 {
                result.blocked.insert(
                    id.clone(),
                    format!(
                        "dependency {dependency}: expected one installed identity, found {}",
                        candidates.len()
                    ),
                );
                continue;
            }
            let target = candidates[0];
            edges.get_mut(id).unwrap().insert(target.id.clone());
            if let Some(range) = manifest.dependencies.get(dependency) {
                match dependency_version_matches(&target.version, range) {
                    Ok(true) => {}
                    _ => {
                        result.blocked.insert(
                            id.clone(),
                            format!(
                                "dependency {dependency} requires {range}, installed {}",
                                target.version
                            ),
                        );
                    }
                }
            }
        }
    }
    // Fixed point propagates missing, disabled and incompatible transitive dependencies.
    loop {
        let additions: Vec<_> = edges
            .iter()
            .filter(|(id, _)| !result.blocked.contains_key(*id))
            .filter_map(|(id, deps)| {
                deps.iter()
                    .find(|dep| result.blocked.contains_key(*dep))
                    .map(|dep| {
                        (
                            id.clone(),
                            format!("dependency {dep} is unavailable: {}", result.blocked[dep]),
                        )
                    })
            })
            .collect();
        if additions.is_empty() {
            break;
        }
        result.blocked.extend(additions);
    }
    let mut remaining: BTreeSet<_> = edges
        .keys()
        .filter(|id| !result.blocked.contains_key(*id))
        .cloned()
        .collect();
    let mut admitted = BTreeSet::new();
    loop {
        let ready: Vec<_> = remaining
            .iter()
            .filter(|id| edges[*id].iter().all(|dep| admitted.contains(dep)))
            .cloned()
            .collect();
        if ready.is_empty() {
            break;
        }
        for id in ready {
            remaining.remove(&id);
            admitted.insert(id.clone());
            result.order.push(id);
        }
    }
    for id in remaining {
        result
            .blocked
            .insert(id, "dependency cycle or dependency on a cycle".into());
    }
    for manifest in manifests {
        let mut diagnostics = Vec::new();
        for (id, range) in &manifest.optional_dependencies {
            let candidates: Vec<_> = manifests
                .iter()
                .filter(|candidate| matches_id(&candidate.id, id))
                .collect();
            let reason = match candidates.as_slice() {
                [] => Some("not installed".to_string()),
                [candidate] => {
                    if let Some(reason) = result.blocked.get(&candidate.id) {
                        Some(format!("provider unavailable: {reason}"))
                    } else if !dependency_version_matches(&candidate.version, range)
                        .unwrap_or(false)
                    {
                        Some(format!("requires {range}, installed {}", candidate.version))
                    } else {
                        None
                    }
                }
                _ => Some(format!(
                    "ambiguous provider identity ({} matches)",
                    candidates.len()
                )),
            };
            if let Some(reason) = reason {
                diagnostics.push(format!(
                    "optional dependency {id}: {reason}; integration unavailable"
                ));
            }
        }
        if !diagnostics.is_empty() {
            result
                .optional_diagnostics
                .insert(manifest.id.clone(), diagnostics);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_dependencies_degrade_without_blocking_or_creating_required_edges() {
        let mut app = plugin("app", &[]);
        app.optional_dependencies
            .insert("provider".into(), "^2.0".into());
        let missing = resolve(&[&app], None, "1.3.0");
        assert_eq!(missing.order, vec!["app"]);
        assert!(missing.blocked.is_empty());
        assert!(missing.optional_diagnostics["app"][0].contains("not installed"));
        let mut provider = plugin("provider", &[]);
        let conflict = resolve(&[&app, &provider], None, "1.3.0");
        assert!(!conflict.blocked.contains_key("app"));
        assert!(conflict.optional_diagnostics["app"][0].contains("requires ^2.0"));
        provider.version = "2.1.0".into();
        assert!(
            !resolve(&[&app, &provider], None, "1.3.0")
                .optional_diagnostics
                .contains_key("app")
        );
        let disabled = resolve(
            &[&app, &provider],
            Some(&BTreeSet::from(["app".into()])),
            "1.3.0",
        );
        assert_eq!(disabled.order, vec!["app"]);
        assert!(disabled.optional_diagnostics["app"][0].contains("disabled"));
    }
    fn plugin(id: &str, deps: &[(&str, &str)]) -> PluginManifest {
        let mut m = PluginManifest::new(id, "1.0.0", "main.wasm", vec![]).unwrap();
        m.dependencies = deps
            .iter()
            .map(|(id, range)| (id.to_string(), range.to_string()))
            .collect();
        m
    }
    #[test]
    fn orders_transitive_dependencies_and_blocks_disabled_or_incompatible_roots() {
        let base = plugin("base", &[]);
        let mid = plugin("mid", &[("base", "^1.0")]);
        let app = plugin("app", &[("mid", "^1.0")]);
        let all = [&app, &base, &mid];
        assert_eq!(
            resolve(&all, None, "1.5.0").order,
            vec!["base", "mid", "app"]
        );
        let enabled = BTreeSet::from(["app".into(), "mid".into()]);
        let graph = resolve(&all, Some(&enabled), "1.5.0");
        assert!(graph.order.is_empty());
        assert!(graph.blocked["app"].contains("base"));
        let mut base = base;
        base.min_host_version = Some("9.0.0".into());
        assert!(
            resolve(&[&app, &base, &mid], None, "1.5.0")
                .blocked
                .contains_key("app")
        );
    }
    #[test]
    fn cycles_missing_versions_and_ambiguous_sources_never_execute() {
        let a = plugin("a", &[("b", "^1")]);
        let b = plugin("b", &[("a", "^1")]);
        let independent = plugin("ok", &[]);
        let graph = resolve(&[&a, &b, &independent], None, "1.5.0");
        assert_eq!(graph.order, vec!["ok"]);
        assert!(graph.blocked["a"].contains("cycle"));
        let wrong = plugin("app", &[("base", "^2")]);
        let base = plugin("base@one", &[]);
        let other = plugin("base@two", &[]);
        assert!(resolve(&[&wrong, &base], None, "1.5.0").blocked["app"].contains("requires"));
        assert!(
            resolve(&[&wrong, &base, &other], None, "1.5.0").blocked["app"].contains("found 2")
        );
        assert!(resolve(&[&wrong], None, "1.5.0").blocked["app"].contains("found 0"));
    }
}
