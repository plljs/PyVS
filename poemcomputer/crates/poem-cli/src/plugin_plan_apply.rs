//! Whole-plan preparation and publication from owned local package bytes.
//! Marketplace labels require actual cryptographic proof, never a caller assertion.
use super::*;
use crate::plugin_group_transaction::{
    GroupJournal, GroupStoreLock, PackageChange, PayloadFingerprint,
};
use poem_config::commands::PluginSettingsBatchGuard;
use poem_i18n::{t, t_with_params};
use std::collections::{BTreeMap, BTreeSet};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ApplyInput {
    plan: poem_plugins::dependency_plan::DependencyPlan,
    prepared: Vec<PreparedSource>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedSource {
    source: LocalSource,
}
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum LocalSource {
    Directory {
        path: String,
    },
    LocalArchive {
        path: String,
    },
    MarketplaceArchive {
        path: String,
        #[serde(alias = "sourceUrl")]
        source_url: String,
        signature: String,
        #[serde(alias = "signingKeyId")]
        signing_key_id: String,
        #[serde(alias = "signatureAlgorithm")]
        signature_algorithm: String,
    },
}
impl LocalSource {
    fn path(&self) -> &str {
        match self {
            Self::Directory { path }
            | Self::LocalArchive { path }
            | Self::MarketplaceArchive { path, .. } => path,
        }
    }
    fn locked_source(&self) -> &str {
        match self {
            Self::MarketplaceArchive { source_url, .. } => source_url,
            _ => self.path(),
        }
    }
}
struct MarketplaceBinding {
    proof: poem_plugins::artifact_verification::VerifiedArtifact,
    archive: tempfile::NamedTempFile,
    source_url: String,
    staging: PathBuf,
}
impl MarketplaceBinding {
    fn check(&self, policy: &Path) -> Result<poem_plugins::install_receipt::Source, CliError> {
        let bytes = read_bounded(self.archive.path(), MAX_PLUGIN_BYTES as usize)?;
        let actual = load_plugin_source(&self.staging)?;
        self.proof
            .recheck(
                &bytes,
                &actual.manifest.id,
                &actual.manifest.version,
                &self.source_url,
                policy,
            )
            .map_err(invalid)
    }
}
fn invalid(reason: impl Into<String>) -> CliError {
    CliError::InvalidInput {
        reason: reason.into(),
    }
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Check ancestors before canonicalization, including Windows junctions.
pub(super) fn checked_path(path: &Path) -> Result<PathBuf, CliError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid(t("cli.pluginPlanApply.pathsNotAbsolute")));
    }
    for ancestor in path.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)
            .map_err(|e| file_error(ancestor, &t("cli.pluginPlanApply.inspectPlanPath"), e))?;
        if unsafe_metadata(&metadata) {
            return Err(invalid(t("cli.pluginPlanApply.pathSymlinkOrReparse")));
        }
    }
    fs::canonicalize(path)
        .map_err(|e| file_error(path, &t("cli.pluginPlanApply.resolvePlanPath"), e))
}
fn unsafe_metadata(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
pub(super) fn check_tree(root: &Path) -> Result<(), CliError> {
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0usize;
    while let Some(path) = pending.pop() {
        count += 1;
        if count > MAX_PLUGIN_FILES.saturating_mul(2).saturating_add(1) {
            return Err(invalid(t("cli.pluginPlanApply.treeEntryBudget")));
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|e| file_error(&path, &t("cli.pluginPlanApply.inspectPackageTree"), e))?;
        if unsafe_metadata(&metadata) {
            return Err(invalid(t("cli.pluginPlanApply.packageReparsePoint")));
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(&path)
                .map_err(|e| file_error(&path, &t("cli.pluginPlanApply.readPackageTree"), e))?
            {
                pending.push(
                    entry
                        .map_err(|e| {
                            file_error(&path, &t("cli.pluginPlanApply.readPackageEntry"), e)
                        })?
                        .path(),
                );
            }
        } else if !metadata.is_file() {
            return Err(invalid(t("cli.pluginPlanApply.packageUnsupportedEntry")));
        }
    }
    Ok(())
}
fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>, CliError> {
    let file = File::open(path)
        .map_err(|e| file_error(path, &t("cli.pluginPlanApply.readMetadata"), e))?;
    if !file
        .metadata()
        .map_err(|e| file_error(path, &t("cli.pluginPlanApply.inspectMetadata"), e))?
        .is_file()
    {
        return Err(invalid(t("cli.pluginPlanApply.metadataNotRegularFile")));
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| file_error(path, &t("cli.pluginPlanApply.readMetadata"), e))?;
    if bytes.len() > max {
        return Err(invalid(t("cli.pluginPlanApply.metadataByteBudget")));
    }
    Ok(bytes)
}
fn installed_candidate(
    plugin: &DiscoveredPlugin,
) -> Result<poem_plugins::dependency_plan::InstalledCandidateInput, CliError> {
    let root = checked_path(&plugin.root_dir)?;
    check_tree(&root)?;
    let before = PayloadFingerprint::capture(&root).map_err(invalid)?;
    let manifest =
        poem_plugins::dependency_plan::manifest_value_for_plan(plugin).map_err(invalid)?;
    check_tree(&root)?;
    if PayloadFingerprint::capture(&root).map_err(invalid)? != before {
        return Err(invalid(t("cli.pluginPlanApply.installedChangedCapturing")));
    }
    Ok(poem_plugins::dependency_plan::InstalledCandidateInput {
        manifest,
        root: root.display().to_string(),
        content_sha256: before.content_sha256,
        receipt_sha256: before.receipt_sha256,
    })
}

/// Actual installed snapshots for GUI/CLI planning. No synthetic source URL is
/// assigned to retained packages and no package or receipt is modified.
pub(super) fn installed_candidates(
    context: &CliContext,
) -> Result<Vec<poem_plugins::dependency_plan::InstalledCandidateInput>, CliError> {
    let report = crate::runtime::plugin_discovery_report_for_runtime(context)?;
    if !report.diagnostics.is_empty() {
        return Err(invalid(t(
            "cli.pluginPlanApply.discoveryIncompleteCandidates",
        )));
    }
    report.plugins.iter().map(installed_candidate).collect()
}

pub(super) fn apply_plan(
    context: &mut CliContext,
    input_path: &Path,
    held_store_lock: &File,
) -> Result<String, CliError> {
    apply_plan_with_options(context, input_path, held_store_lock, false)
}

pub(super) fn apply_plan_with_options(
    context: &mut CliContext,
    input_path: &Path,
    held_store_lock: &File,
    allow_downgrade: bool,
) -> Result<String, CliError> {
    require_plugin_write(context)?;
    let input_path = checked_path(input_path)?;
    let input: ApplyInput = serde_json::from_slice(&read_bounded(&input_path, 8 * 1024 * 1024)?)
        .map_err(|e| {
            invalid(t_with_params(
                "cli.pluginPlanApply.invalidApplyPlan",
                &[("error", &e.to_string())],
            ))
        })?;
    if input.prepared.len() != input.plan.packages.len()
        || input.prepared.is_empty()
        || input.prepared.len() > 64
    {
        return Err(invalid(t("cli.pluginPlanApply.requires1to64Sources")));
    }
    let store = checked_path(&prepare_plugins_dir(context)?)?;
    let mut owned_stages = Vec::new();
    let result = GroupStoreLock::with_held_lock(&store, held_store_lock, |lease| {
        Ok(apply_under_lease(
            context,
            &input,
            &store,
            lease,
            &mut owned_stages,
            allow_downgrade,
        ))
    })
    .map_err(invalid)?;
    result.map_err(|error| {
        let retained = owned_stages
            .iter()
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>();
        if retained.is_empty() {
            error
        } else {
            invalid(t_with_params(
                "cli.pluginPlanApply.retainedStagingDirs",
                &[
                    ("error", &error.to_string()),
                    ("paths", &retained.join(", ")),
                ],
            ))
        }
    })
}

fn apply_under_lease(
    context: &mut CliContext,
    input: &ApplyInput,
    store: &Path,
    lease: &GroupStoreLock,
    owned_stages: &mut Vec<PathBuf>,
    allow_downgrade: bool,
) -> Result<String, CliError> {
    crate::settings_path::reload_context_after_settings_commit(context)?;
    let policy_path = poem_plugins::source_policy::default_path();
    let policy_before = poem_plugins::source_policy::snapshot(&policy_path).map_err(invalid)?;
    let captured_index = index_revision::capture(store).map_err(invalid)?;
    let before_index = captured_index.bytes;
    let before_index_state = captured_index.state;
    let report = crate::runtime::plugin_discovery_report_for_runtime(context)?;
    if !report.diagnostics.is_empty() {
        return Err(invalid(t(
            "cli.pluginPlanApply.pluginDiscoveryIncompleteRepair",
        )));
    }
    let installed = report.plugins;
    let mut baseline = BTreeMap::new();
    for plugin in &installed {
        checked_path(&plugin.root_dir)?;
        check_tree(&plugin.root_dir)?;
        if baseline
            .insert(
                plugin.manifest.id.clone(),
                PayloadFingerprint::capture(&plugin.root_dir).map_err(invalid)?,
            )
            .is_some()
        {
            return Err(invalid(t("cli.pluginPlanApply.identityAmbiguous")));
        }
    }
    let retained_actual = installed
        .iter()
        .filter(|plugin| {
            input
                .plan
                .retained
                .iter()
                .any(|lock| lock.id == plugin.manifest.id)
        })
        .map(installed_candidate)
        .collect::<Result<Vec<_>, _>>()?;
    poem_plugins::dependency_plan::verify_retained(&input.plan, &retained_actual)
        .map_err(invalid)?;
    let mut index: Value = before_index
        .as_ref()
        .map(|b| serde_json::from_slice(b))
        .transpose()
        .map_err(|e| {
            invalid(t_with_params(
                "cli.pluginPlanApply.invalidInstalledIndex",
                &[("error", &e.to_string())],
            ))
        })?
        .unwrap_or_else(|| serde_json::json!({}));
    let index_root = index
        .as_object_mut()
        .ok_or_else(|| invalid(t("cli.pluginPlanApply.indexMustBeObject")))?;
    index_root.insert("version".into(), 2.into());
    let index_plugins = index_root
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid(t("cli.pluginPlanApply.indexPluginsMustBeObject")))?;
    let mut manifests = Vec::new();
    let mut changes = Vec::new();
    let mut seen_sources = BTreeSet::new();
    let mut seen_targets = BTreeSet::new();
    let mut staged_plugins = Vec::new();
    let mut marketplace_bindings = Vec::new();
    for (locked, item) in input.plan.packages.iter().zip(&input.prepared) {
        if locked.source != item.source.locked_source() {
            return Err(invalid(t("cli.pluginPlanApply.preparedSourceMismatch")));
        }
        let source = checked_path(Path::new(item.source.path()))?;
        if source == store || source.starts_with(&store) || !seen_sources.insert(source.clone()) {
            return Err(invalid(t("cli.pluginPlanApply.sourcesUnique")));
        }
        let target_name = validated_target_name(&locked.id)?.to_owned();
        if !seen_targets.insert(target_name.to_ascii_lowercase()) {
            return Err(invalid(t("cli.pluginPlanApply.targetsCollide")));
        }
        let target = store.join(&target_name);
        let current = installed.iter().find(|p| p.manifest.id == locked.id);
        if let Some(current) = current {
            ensure_managed_plugin_path(&store, current)?;
            if checked_path(&current.root_dir)? != target {
                return Err(invalid(t("cli.pluginPlanApply.managedTargetMismatch")));
            }
            if compare_versions(&locked.version, &current.manifest.version).is_lt() {
                if !allow_downgrade {
                    return Err(invalid(t("cli.pluginPlanApply.downgradeNeedsFlag")));
                }
                let LocalSource::MarketplaceArchive { source_url, .. } = &item.source else {
                    return Err(invalid(t(
                        "cli.pluginPlanApply.downgradeNeedsSignedArchive",
                    )));
                };
                let configured = std::env::var("POEM_PLUGIN_MARKETPLACE_URL")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .or_else(|| {
                        context
                            .runtime_config
                            .project
                            .legacy_extra
                            .get("pluginMarketplaceUrl")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .ok_or_else(|| {
                        invalid(t("cli.pluginPlanApply.downgradeNeedsMarketplaceUrl"))
                    })?;
                let configured =
                    poem_config::settings_patch::normalize_marketplace_url(Some(&configured))
                        .map_err(invalid)?
                        .ok_or_else(|| invalid(t("cli.pluginPlanApply.marketplaceUrlEmpty")))?;
                let mut endpoint =
                    url::Url::parse(&configured).map_err(|e| invalid(e.to_string()))?;
                let path = endpoint.path().trim_end_matches('/');
                let path = if path.ends_with("/api/v1/plugins") {
                    path.to_owned()
                } else {
                    format!("{path}/api/v1/plugins")
                };
                endpoint.set_path(&path);
                if poem_plugins::artifact_verification::marketplace_source_id(source_url)
                    .map_err(invalid)?
                    != poem_plugins::artifact_verification::marketplace_source_id(endpoint.as_str())
                        .map_err(invalid)?
                {
                    return Err(invalid(t("cli.pluginPlanApply.downgradeSourceMismatch")));
                }
            }
        } else if fs::symlink_metadata(&target).is_ok() {
            return Err(invalid(t("cli.pluginPlanApply.targetExistsUndiscovered")));
        }
        let staging_name = format!(".install-plan-{}", Uuid::new_v4());
        let staging = store.join(&staging_name);
        // UUID paths are created exclusively. On preparation error retain the
        // hidden directory as evidence; never recursively delete an unknown tree.
        let (origin, content, source_identity) = match &item.source {
            LocalSource::Directory { .. } => {
                if !source.is_dir() {
                    return Err(invalid(t("cli.pluginPlanApply.directorySourceNotDir")));
                }
                check_tree(&source)?;
                let source_identity = load_plugin_source(&source)?.manifest.id;
                let before = fingerprint_tree(&source)?;
                if before != locked.sha256 {
                    return Err(invalid(t("cli.pluginPlanApply.directoryDigestMismatch")));
                }
                fs::create_dir(&staging).map_err(|e| {
                    file_error(&staging, &t("cli.pluginPlanApply.createOwnedStaging"), e)
                })?;
                owned_stages.push(staging.clone());
                copy_directory_contents(&source, &staging, &source)?;
                check_tree(&source)?;
                check_tree(&staging)?;
                if fingerprint_tree(&source)? != before || fingerprint_tree(&staging)? != before {
                    return Err(invalid(t("cli.pluginPlanApply.directorySourceChanged")));
                }
                (
                    poem_plugins::install_receipt::Source::directory(&source).map_err(invalid)?,
                    before,
                    source_identity,
                )
            }
            LocalSource::LocalArchive { .. } => {
                if !source.is_file() {
                    return Err(invalid(t("cli.pluginPlanApply.archiveSourceNotFile")));
                }
                let owned =
                    poem_plugins::source_policy::checked_archive_copy(&source).map_err(invalid)?;
                let archive_sha256 = archive_digest(owned.path())?;
                if archive_sha256 != locked.sha256 {
                    return Err(invalid(t("cli.pluginPlanApply.archiveDigestMismatch")));
                }
                fs::create_dir(&staging).map_err(|e| {
                    file_error(&staging, &t("cli.pluginPlanApply.createOwnedStaging"), e)
                })?;
                owned_stages.push(staging.clone());
                let archive_manifest = poem_plugins::pvix::extract_archive(owned.path(), &staging)
                    .map_err(|e| invalid(e.to_string()))?;
                check_tree(&staging)?;
                let content = fingerprint_tree(&staging)?;
                (
                    poem_plugins::install_receipt::Source::LocalArchive { archive_sha256 },
                    content,
                    archive_manifest.id,
                )
            }
            LocalSource::MarketplaceArchive {
                source_url,
                signature,
                signing_key_id,
                signature_algorithm,
                ..
            } => {
                if !source.is_file() {
                    return Err(invalid(t("cli.pluginPlanApply.marketplaceNotOwnedFile")));
                }
                let archive =
                    poem_plugins::source_policy::checked_archive_copy(&source).map_err(invalid)?;
                let bytes = read_bounded(archive.path(), MAX_PLUGIN_BYTES as usize)?;
                let proof = poem_plugins::artifact_verification::verify_marketplace_bytes(
                    &bytes,
                    &poem_plugins::artifact_verification::MarketplaceArtifact {
                        plugin_id: &locked.id,
                        plugin_version: &locked.version,
                        sha256: &locked.sha256,
                        signature,
                        signature_algorithm,
                        signing_key_id,
                        source_url,
                    },
                    &policy_path,
                )
                .map_err(invalid)?;
                let payload = tempfile::tempdir().map_err(|e| invalid(e.to_string()))?;
                let root = poem_plugins::artifact_verification::extract_marketplace_archive(
                    &bytes,
                    payload.path(),
                )
                .map_err(invalid)?;
                let actual = load_plugin_source(&root)?;
                if actual.config_format == poem_plugins::ConfigFormat::Skill {
                    return Err(invalid(t(
                        "cli.pluginPlanApply.skillNeedsPersistentManifest",
                    )));
                }
                let origin = proof
                    .recheck(
                        &bytes,
                        &actual.manifest.id,
                        &actual.manifest.version,
                        source_url,
                        &policy_path,
                    )
                    .map_err(invalid)?;
                check_tree(&root)?;
                let content = fingerprint_tree(&root)?;
                fs::create_dir(&staging).map_err(|e| {
                    file_error(
                        &staging,
                        &t("cli.pluginPlanApply.createMarketplaceStaging"),
                        e,
                    )
                })?;
                owned_stages.push(staging.clone());
                copy_directory_contents(&root, &staging, &root)?;
                check_tree(&staging)?;
                if fingerprint_tree(&staging)? != content {
                    return Err(invalid(t("cli.pluginPlanApply.marketplaceStagingMismatch")));
                }
                marketplace_bindings.push(MarketplaceBinding {
                    proof,
                    archive,
                    source_url: source_url.clone(),
                    staging: staging.clone(),
                });
                (origin, content, actual.manifest.id)
            }
        };
        let mut staged =
            PluginDiscovery::discover_plugin_dir(&staging).map_err(|e| invalid(e.to_string()))?;
        if staged.config_format == poem_plugins::ConfigFormat::Skill {
            // Standalone identities are derived from the real source directory,
            // never from the random staging basename or the caller's lock.
            staged.manifest.id = source_identity;
        }
        validate_manifest_assets(&staged)?;
        let actual =
            poem_plugins::dependency_plan::manifest_value_for_plan(&staged).map_err(invalid)?;
        if staged.manifest.id != locked.id
            || staged.manifest.version != locked.version
            || digest(actual.to_string().as_bytes()) != locked.manifest_sha256
        {
            return Err(invalid(t("cli.pluginPlanApply.stagedManifestMismatch")));
        }
        poem_plugins::install_receipt::write(
            &staging,
            &locked.id,
            &locked.version,
            &content,
            origin,
        )
        .map_err(invalid)?;
        let expected_new = PayloadFingerprint::capture(&staging).map_err(invalid)?;
        changes.push(PackageChange {
            id: locked.id.clone(),
            target_name,
            staging_name,
            expected_old: baseline.get(&locked.id).cloned(),
            expected_new,
        });
        // Existing scope metadata is preserved; unrelated indexed copies remain.
        let entries = index_plugins
            .entry(locked.id.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| invalid(t("cli.pluginPlanApply.indexEntryMustBeArray")))?;
        let mut record = None;
        let mut retained = Vec::new();
        for entry in entries.drain(..) {
            let matches = entry
                .get("installPath")
                .and_then(Value::as_str)
                .is_some_and(|p| {
                    let p = Path::new(p);
                    let p = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        store.join(p)
                    };
                    fs::canonicalize(&p).unwrap_or(p) == target
                });
            if matches {
                if record.replace(entry).is_some() {
                    return Err(invalid(t("cli.pluginPlanApply.duplicateIndexedTarget")));
                }
            } else {
                retained.push(entry);
            }
        }
        let mut record = record.unwrap_or_else(|| serde_json::json!({"scope":"user"}));
        if !record.is_object() {
            return Err(invalid(t("cli.pluginPlanApply.indexRecordMustBeObject")));
        }
        record["version"] = locked.version.clone().into();
        record["installPath"] = target.display().to_string().into();
        retained.push(record);
        *entries = retained;
        manifests.push(actual);
        staged_plugins.push(staged);
    }
    let installed_manifests = installed
        .iter()
        .map(|p| p.manifest.clone())
        .collect::<Vec<_>>();
    let order = poem_plugins::dependency_plan::verify_manifest_set(
        &input.plan,
        &manifests,
        &installed_manifests,
        plugin_host_version(),
    )
    .map_err(invalid)?;
    // Pin every installed consumer again after preparation, including packages
    // outside this plan and external readonly discovery roots.
    for plugin in &installed {
        checked_path(&plugin.root_dir)?;
        check_tree(&plugin.root_dir)?;
        if PayloadFingerprint::capture(&plugin.root_dir).map_err(invalid)?
            != baseline[&plugin.manifest.id]
        {
            return Err(invalid(t("cli.pluginPlanApply.consumerChangedPreparing")));
        }
    }
    let refreshed = crate::runtime::plugin_discovery_report_for_runtime(context)?;
    let installed_identity = installed
        .iter()
        .map(|p| (&p.manifest.id, &p.root_dir))
        .collect::<BTreeSet<_>>();
    let refreshed_identity = refreshed
        .plugins
        .iter()
        .map(|p| (&p.manifest.id, &p.root_dir))
        .collect::<BTreeSet<_>>();
    if !refreshed.diagnostics.is_empty() || installed_identity != refreshed_identity {
        return Err(invalid(t(
            "cli.pluginPlanApply.consumerSetChangedPreparing",
        )));
    }
    let retained_actual = refreshed
        .plugins
        .iter()
        .filter(|plugin| {
            input
                .plan
                .retained
                .iter()
                .any(|lock| lock.id == plugin.manifest.id)
        })
        .map(installed_candidate)
        .collect::<Result<Vec<_>, _>>()?;
    poem_plugins::dependency_plan::verify_retained(&input.plan, &retained_actual)
        .map_err(invalid)?;
    if index_revision::snapshot(store).map_err(invalid)? != before_index_state {
        return Err(invalid(t(
            "cli.pluginPlanApply.indexRevisionChangedPreparing",
        )));
    }
    // Source-policy writers use this exact persistent inode. Keep its lease
    // through publication and recovery, ahead of the settings lease.
    let _policy_lock =
        poem_plugins::persistence::exclusive_lock(&policy_path.with_extension("lock"))
            .map_err(invalid)?;
    let current_policy = poem_plugins::source_policy::snapshot(&policy_path).map_err(invalid)?;
    if current_policy.revision != policy_before.revision {
        return Err(invalid(t("cli.pluginPlanApply.policyChangedPreparing")));
    }
    for binding in &marketplace_bindings {
        let source = binding.check(&policy_path)?;
        if poem_plugins::install_receipt::read(&binding.staging)
            .map_err(invalid)?
            .is_none_or(|receipt| receipt.source != source)
        {
            return Err(invalid(t("cli.pluginPlanApply.stagedProvenanceMismatch")));
        }
    }
    for staged in &staged_plugins {
        let receipt = poem_plugins::install_receipt::read(&staged.root_dir)
            .map_err(invalid)?
            .ok_or_else(|| invalid(t("cli.pluginPlanApply.preparedLostReceipt")))?;
        receipt
            .source
            .check(&current_policy.policy)
            .map_err(invalid)?;
    }
    // Validate the proposed store's surviving sources. A revoked old package
    // must remain replaceable by a newly checked artifact; it is retained only
    // as a rollback snapshot, never admitted as an executable contribution.
    let replacements = staged_plugins
        .iter()
        .map(|p| p.manifest.id.as_str())
        .collect::<BTreeSet<_>>();
    for consumer in installed
        .iter()
        .filter(|p| !replacements.contains(p.manifest.id.as_str()))
    {
        verify_plugin_source(context, consumer)?;
    }
    let settings_path = crate::config::get_config_path_for_source(context, None)?;
    let ids = input
        .plan
        .packages
        .iter()
        .map(|p| p.id.clone())
        .collect::<Vec<_>>();
    let guard =
        PluginSettingsBatchGuard::lock(&settings_path, &ids).map_err(|e| invalid(e.to_string()))?;
    let before = guard.snapshots().map_err(|e| invalid(e.to_string()))?;
    let mut enabled = context
        .runtime_config
        .project
        .enabled_plugins
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut patch = BTreeMap::new();
    for id in &ids {
        let existing = baseline.contains_key(id);
        let value = before[id].value.clone();
        let inherited_disabled = context
            .runtime_config
            .project
            .enabled_plugins_raw
            .iter()
            .any(|(request, value)| {
                value.as_bool() == Some(false)
                    && poem_plugins::dependency_graph::matches_id(id, request)
            });
        if !existing && value.is_none() && !inherited_disabled {
            patch.insert(id.clone(), Some(true.into()));
            enabled.insert(id.clone());
        } else {
            patch.insert(id.clone(), value.clone());
        }
        if value.as_ref().and_then(Value::as_bool) == Some(false) || inherited_disabled {
            enabled.remove(id);
        }
    }
    let mut final_manifests = installed
        .iter()
        .filter(|p| !replacements.contains(p.manifest.id.as_str()))
        .map(|p| &p.manifest)
        .collect::<Vec<_>>();
    final_manifests.extend(staged_plugins.iter().map(|p| &p.manifest));
    // Package adapters can add effective dependency/host declarations absent
    // from the raw JSON shape used for the lock. Validate that actual graph too,
    // including disabled packages, before checking the enabled subset.
    let actual_graph =
        poem_plugins::dependency_graph::resolve(&final_manifests, None, plugin_host_version());
    if !actual_graph.blocked.is_empty() {
        return Err(invalid(t_with_params(
            "cli.pluginPlanApply.invalidPreparedGraph",
            &[("blocked", &format!("{:?}", actual_graph.blocked))],
        )));
    }
    let active_graph = poem_plugins::dependency_graph::resolve(
        &final_manifests,
        Some(&enabled),
        plugin_host_version(),
    );
    if let Some((id, reason)) = active_graph
        .blocked
        .iter()
        .find(|(id, _)| enabled.contains(*id))
    {
        return Err(invalid(t_with_params(
            "cli.pluginPlanApply.enabledPluginBlocked",
            &[("id", &id.to_string()), ("reason", &reason.to_string())],
        )));
    }
    let next = guard.prepare(&patch).map_err(|e| invalid(e.to_string()))?;
    let affected = poem_plugins::dependency_graph::affected_consumers(
        &final_manifests,
        &ids.iter().cloned().collect(),
    );
    // Shutdown can call transport code. Do not hold settings/policy locks while
    // retiring those transports; revalidate both before creating the journal.
    drop(guard);
    drop(_policy_lock);
    {
        let mut controller = context
            .mcp_runtime
            .lock()
            .map_err(|_| invalid(t("cli.pluginPlanApply.mcpUnavailableBeforePublish")))?;
        for id in &affected {
            controller.retire_plugin(id);
        }
    }
    let _policy_lock =
        poem_plugins::persistence::exclusive_lock(&policy_path.with_extension("lock"))
            .map_err(invalid)?;
    if poem_plugins::source_policy::snapshot(&policy_path)
        .map_err(invalid)?
        .revision
        != current_policy.revision
    {
        return Err(invalid(t("cli.pluginPlanApply.policyChangedRetiring")));
    }
    for binding in &marketplace_bindings {
        binding.check(&policy_path)?;
    }
    let mut guard =
        PluginSettingsBatchGuard::lock(&settings_path, &ids).map_err(|e| invalid(e.to_string()))?;
    if guard.snapshots().map_err(|e| invalid(e.to_string()))? != before {
        return Err(invalid(t("cli.pluginPlanApply.settingsChangedRetiring")));
    }
    let retained_actual = installed
        .iter()
        .filter(|plugin| {
            input
                .plan
                .retained
                .iter()
                .any(|lock| lock.id == plugin.manifest.id)
        })
        .map(installed_candidate)
        .collect::<Result<Vec<_>, _>>()?;
    poem_plugins::dependency_plan::verify_retained(&input.plan, &retained_actual)
        .map_err(invalid)?;
    let after_index = serde_json::to_vec_pretty(&index).map_err(|e| invalid(e.to_string()))?;
    let mut journal = GroupJournal::prepare_with_index_snapshot(
        &lease,
        &input.plan.plan_sha256,
        &changes,
        &before_index_state,
        &after_index,
        Some((&guard, next.clone())),
    )
    .map_err(invalid)?;
    let publication = (|| -> Result<(), String> {
        journal.publish_packages(Some(&guard))?;
        journal.publish_index(&after_index, Some(&guard))?;
        guard
            .publish_prepared(&before, &next, || Ok(()))
            .map_err(|e| e.to_string())?;
        journal.mark_committed(Some(&guard))
    })();
    // Reopen the persisted phase after every error: a failed commit-marker write
    // may already have become durable, and settings publication may poison guard.
    if let Err(error) = publication {
        drop(journal);
        drop(guard);
        let pending = GroupJournal::open_pending(&lease, Some(&settings_path))
            .map_err(invalid)?
            .ok_or_else(|| {
                invalid(t_with_params(
                    "cli.pluginPlanApply.publishNoRecoveryJournal",
                    &[("error", &error)],
                ))
            })?;
        let committed = pending.is_committed();
        let mut recovery_guard = PluginSettingsBatchGuard::lock(&settings_path, &ids)
            .map_err(|e| invalid(e.to_string()))?;
        pending
            .recover(Some(&mut recovery_guard))
            .map_err(|recovery| {
                invalid(t_with_params(
                    "cli.pluginPlanApply.publishFailedRecoveryPending",
                    &[("error", &error), ("recovery", &recovery.to_string())],
                ))
            })?;
        if !committed {
            return Err(invalid(t_with_params(
                "cli.pluginPlanApply.publishRolledBack",
                &[("error", &error)],
            )));
        }
    } else {
        journal.finish_committed(Some(&guard)).map_err(|e| {
            invalid(t_with_params(
                "cli.pluginPlanApply.committedRecoveryPending",
                &[("error", &e.to_string())],
            ))
        })?;
        drop(guard);
    }
    crate::settings_path::reload_context_after_settings_commit(context)?;
    invalidate_plugin_runtime(context)?;
    Ok(serde_json::json!({"applied":ids,"retiredPluginLeases":affected,"planSha256":input.plan.plan_sha256,"atomic":true,"finalDependencyOrder":order,"execution":"not_started_by_apply","applyBoundary":"next_query"}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_marketplace_group_requires_real_bytes_signature_and_live_pins_before_publication() {
        use base64::Engine as _;
        use ring::signature::KeyPair;
        for failure in ["signature", "bytes", "revoked", "none"] {
            let temp = tempfile::tempdir().unwrap();
            let _env =
                crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
            let (mut context, store, _) = fixture(temp.path());
            let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[19; 32]).unwrap();
            let key_id = poem_plugins::install_receipt::digest(key.public_key().as_ref());
            let policy_path = poem_plugins::source_policy::default_path();
            let snapshot = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
            let mut policy = snapshot.policy;
            policy.keys.insert(
                key_id.clone(),
                key.public_key()
                    .as_ref()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            );
            if failure == "revoked" {
                policy.keys.remove(&key_id);
                policy.revoked_keys.insert(key_id.clone());
            }
            poem_plugins::source_policy::save(&policy_path, &snapshot.revision, &policy).unwrap();
            let mut candidates = Vec::new();
            let mut prepared = BTreeMap::new();
            for id in ["signed-first", "signed-second"] {
                let source = temp.path().join(id);
                fs::create_dir(&source).unwrap();
                let mut manifest = serde_json::json!({"name":id,"version":"1.0.0"});
                if id == "signed-second" {
                    manifest["dependencies"] =
                        serde_json::json!([{"name":"signed-first","version":"=1.0.0"}]);
                }
                fs::write(source.join("plugin.json"), manifest.to_string()).unwrap();
                fs::write(source.join("payload.txt"), id).unwrap();
                let archive = temp.path().join(format!("{id}.pvix"));
                package_plugin(&source, Some(&archive)).unwrap();
                let bytes = fs::read(&archive).unwrap();
                let hash = digest(&bytes);
                let signed = if failure == "signature" && id == "signed-second" {
                    b"other bytes".as_slice()
                } else {
                    bytes.as_slice()
                };
                let signature =
                    base64::engine::general_purpose::STANDARD.encode(key.sign(signed).as_ref());
                if failure == "bytes" && id == "signed-second" {
                    fs::write(&archive, b"tampered").unwrap();
                }
                let url = format!("https://example.invalid/packages/{id}");
                candidates.push(poem_plugins::dependency_plan::CandidateInput {
                    manifest,
                    source: url.clone(),
                    sha256: hash,
                });
                prepared.insert(id.to_string(),serde_json::json!({"source":{"kind":"marketplace_archive","path":archive,"source_url":url,"signature":signature,"signing_key_id":key_id,"signature_algorithm":"ed25519"}}));
            }
            let plan = poem_plugins::dependency_plan::plan(
                poem_plugins::dependency_plan::PlanInput {
                    roots: BTreeMap::from([("signed-second".into(), "*".into())]),
                    candidates,
                },
                plugin_host_version(),
            )
            .unwrap();
            let sources = plan
                .packages
                .iter()
                .map(|p| prepared[&p.id].clone())
                .collect::<Vec<_>>();
            let input = temp.path().join("signed-plan.json");
            fs::write(
                &input,
                serde_json::json!({"plan":plan,"prepared":sources}).to_string(),
            )
            .unwrap();
            let settings = crate::config::get_config_path_for_source(&context, None).unwrap();
            let settings_before = fs::read(&settings).ok();
            let result = render_plugin(
                &mut context,
                &["apply-plan".into(), input.display().to_string()],
            );
            if failure != "none" {
                assert!(result.is_err(), "{failure}");
                assert!(
                    !store.join("signed-first").exists() && !store.join("signed-second").exists()
                );
                assert!(!store.join("installed_plugins.json").exists());
                assert_eq!(fs::read(settings).ok(), settings_before);
            } else {
                let result: Value = serde_json::from_str(&result.unwrap()).unwrap();
                assert_eq!(result["atomic"], true);
                for id in ["signed-first", "signed-second"] {
                    let receipt = poem_plugins::install_receipt::read(&store.join(id))
                        .unwrap()
                        .unwrap();
                    assert!(
                        matches!(receipt.source,poem_plugins::install_receipt::Source::VerifiedMarketplace {key_fingerprint,..} if key_fingerprint==key_id)
                    );
                }
            }
        }
    }
    fn fixture(root: &Path) -> (CliContext, PathBuf, PathBuf) {
        let store = root.join("installed");
        fs::create_dir(&store).unwrap();
        let settings = root.join(".poemrc.json");
        fs::write(&settings, r#"{"language":"en"}"#).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root);
        context.allow_write = true;
        context.runtime_config =
            poem_config::ResolvedConfig::new(poem_config::ProjectConfig::default(), vec![settings]);
        context
            .config
            .insert("plugins.dir".into(), store.display().to_string());
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("plugin.json"),
            r#"{"name":"planned","version":"1.0.0"}"#,
        )
        .unwrap();
        let manifest: Value =
            serde_json::from_slice(&fs::read(source.join("plugin.json")).unwrap()).unwrap();
        let plan = poem_plugins::dependency_plan::plan(serde_json::from_value(serde_json::json!({
            "roots":{"planned":"*"}, "candidates":[{"manifest":manifest,"source":source,"sha256":fingerprint_tree(&source).unwrap()}]
        })).unwrap(), plugin_host_version()).unwrap();
        let input = root.join("apply.json");
        fs::write(&input, serde_json::json!({"plan":plan,"prepared":[{"source":{"kind":"directory","path":source}}]}).to_string()).unwrap();
        (context, store, input)
    }
    #[test]
    fn applies_actual_local_manifest_and_index_in_one_group() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, input) = fixture(temp.path());
        let report: Value = serde_json::from_str(
            &render_plugin(
                &mut context,
                &["apply-plan".into(), input.display().to_string()],
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(report["atomic"], true);
        assert!(store.join("planned/plugin.json").is_file());
        assert!(
            store
                .join("planned")
                .join(poem_plugins::install_receipt::FILE_NAME)
                .is_file()
        );
        let index: Value =
            serde_json::from_slice(&fs::read(store.join("installed_plugins.json")).unwrap())
                .unwrap();
        assert_eq!(index["plugins"]["planned"][0]["version"], "1.0.0");
        assert!(!crate::plugin_group_transaction::has_group_journal(&store).unwrap());
    }
    #[test]
    fn caller_manifest_copy_cannot_replace_actual_manifest_binding() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, input) = fixture(temp.path());
        let mut value: Value = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
        value["prepared"][0]["manifest"] = serde_json::json!({"name":"planned","version":"1.0.0"});
        fs::write(&input, value.to_string()).unwrap();
        let lock =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        assert!(apply_plan(&mut context, &input, &lock).is_err());
        assert!(!store.join("planned").exists());
        assert!(!store.join("installed_plugins.json").exists());
    }

    fn two_package_plan(root: &Path, version: &str, invalid_second: bool) -> PathBuf {
        let mut candidates = Vec::new();
        let mut prepared = Vec::new();
        for id in ["alpha", "beta"] {
            let source = root.join(format!("source-{id}-{version}"));
            fs::create_dir(&source).unwrap();
            let mut manifest = serde_json::json!({"name":id,"version":version});
            if id == "beta" {
                manifest["dependencies"] =
                    serde_json::json!([{"name":"alpha","version":format!("={version}")}]);
            }
            if invalid_second && id == "beta" {
                manifest["entry"] = "missing.js".into();
            }
            fs::write(source.join("plugin.json"), manifest.to_string()).unwrap();
            fs::write(source.join("payload.txt"), format!("{id}@{version}")).unwrap();
            candidates.push(serde_json::json!({"manifest":manifest,"source":source,"sha256":fingerprint_tree(&source).unwrap()}));
            prepared.push(serde_json::json!({"source":{"kind":"directory","path":source}}));
        }
        let plan = poem_plugins::dependency_plan::plan(
            serde_json::from_value(
                serde_json::json!({"roots":{"beta":"*"},"candidates":candidates}),
            )
            .unwrap(),
            plugin_host_version(),
        )
        .unwrap();
        assert_eq!(
            plan.packages
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "beta"]
        );
        let path = root.join(format!("apply-{version}.json"));
        fs::write(
            &path,
            serde_json::json!({"plan":plan,"prepared":prepared}).to_string(),
        )
        .unwrap();
        path
    }
    #[test]
    fn combined_two_package_upgrade_preserves_disabled_settings() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, _) = fixture(temp.path());
        let lock =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        apply_plan(
            &mut context,
            &two_package_plan(temp.path(), "1.0.0", false),
            &lock,
        )
        .unwrap();
        let settings = crate::config::get_config_path_for_source(&context, None).unwrap();
        poem_config::commands::mutate_json_config_atomic(&settings, |object| {
            object.insert(
                "enabledPlugins".into(),
                serde_json::json!({"alpha":false,"beta":false}),
            );
            Ok(())
        })
        .unwrap();
        apply_plan(
            &mut context,
            &two_package_plan(temp.path(), "2.0.0", false),
            &lock,
        )
        .unwrap();
        for id in ["alpha", "beta"] {
            assert_eq!(
                fs::read_to_string(store.join(id).join("payload.txt")).unwrap(),
                format!("{id}@2.0.0")
            );
        }
        let settings: Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
        assert_eq!(settings["enabledPlugins"]["alpha"], false);
        assert_eq!(settings["enabledPlugins"]["beta"], false);
        assert!(!crate::plugin_group_transaction::has_group_journal(&store).unwrap());
    }
    #[test]
    fn downgrade_requires_explicit_flag_and_verified_marketplace_archive() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, _) = fixture(temp.path());
        let lock =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        apply_plan(
            &mut context,
            &two_package_plan(temp.path(), "2.0.0", false),
            &lock,
        )
        .unwrap();
        let older = two_package_plan(temp.path(), "1.0.0", false);
        assert!(
            apply_plan(&mut context, &older, &lock)
                .unwrap_err()
                .to_string()
                .contains("--allow-downgrade")
        );
        assert!(
            apply_plan_with_options(&mut context, &older, &lock, true)
                .unwrap_err()
                .to_string()
                .contains("signed marketplace archive")
        );
        assert_eq!(
            fs::read_to_string(store.join("alpha/payload.txt")).unwrap(),
            "alpha@2.0.0"
        );
        assert!(!crate::plugin_group_transaction::has_group_journal(&store).unwrap());
    }
    #[test]
    fn signed_downgrade_commits_exact_version_and_still_rejects_revocation() {
        use base64::Engine as _;
        use ring::signature::KeyPair;
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, _) = fixture(temp.path());
        let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[29; 32]).unwrap();
        let key_id = poem_plugins::install_receipt::digest(key.public_key().as_ref());
        let policy_path = poem_plugins::source_policy::default_path();
        let snapshot = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
        let mut policy = snapshot.policy;
        policy.keys.insert(
            key_id.clone(),
            key.public_key()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );
        poem_plugins::source_policy::save(&policy_path, &snapshot.revision, &policy).unwrap();
        let make_plan = |version: &str| {
            let source = temp.path().join(format!("restore-{version}"));
            fs::create_dir(&source).unwrap();
            let manifest = serde_json::json!({"name":"restore-signed","version":version});
            fs::write(source.join("plugin.json"), manifest.to_string()).unwrap();
            fs::write(source.join("payload.txt"), version).unwrap();
            let archive = temp.path().join(format!("restore-{version}.pvix"));
            package_plugin(&source, Some(&archive)).unwrap();
            let bytes = fs::read(&archive).unwrap();
            let url = "https://example.invalid/api/v1/plugins";
            let plan = poem_plugins::dependency_plan::plan(
                poem_plugins::dependency_plan::PlanInput {
                    roots: BTreeMap::from([("restore-signed".into(), format!("={version}"))]),
                    candidates: vec![poem_plugins::dependency_plan::CandidateInput {
                        manifest,
                        source: url.into(),
                        sha256: digest(&bytes),
                    }],
                },
                plugin_host_version(),
            )
            .unwrap();
            let input = temp.path().join(format!("restore-{version}.json"));
            fs::write(&input, serde_json::json!({"plan":plan,"prepared":[{"source":{
                "kind":"marketplace_archive","path":archive,"source_url":url,
                "signature":base64::engine::general_purpose::STANDARD.encode(key.sign(&bytes).as_ref()),
                "signing_key_id":key_id,"signature_algorithm":"ed25519"
            }}]}).to_string()).unwrap();
            input.display().to_string()
        };
        let newer = make_plan("2.0.0");
        let older = make_plan("1.0.0");
        render_plugin(&mut context, &["apply-plan".into(), newer.clone()]).unwrap();
        assert!(render_plugin(&mut context, &["apply-plan".into(), older.clone()]).is_err());
        assert_eq!(
            fs::read_to_string(store.join("restore-signed/payload.txt")).unwrap(),
            "2.0.0"
        );
        let settings_path = crate::settings_path::writable_config_file_for_set(&context).unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        let mut settings: Value = fs::read(&settings_path)
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .unwrap_or_else(|| serde_json::json!({}));
        for url in [
            None,
            Some("https://other.invalid"),
            Some("https://example.invalid"),
        ] {
            settings["pluginMarketplaceUrl"] = serde_json::json!(url);
            fs::write(&settings_path, settings.to_string()).unwrap();
            if url != Some("https://example.invalid") {
                let error = render_plugin(
                    &mut context,
                    &[
                        "apply-plan".into(),
                        older.clone(),
                        "--allow-downgrade".into(),
                    ],
                )
                .unwrap_err();
                assert!(
                    error.to_string().contains("marketplace")
                        || error.to_string().contains("pluginMarketplaceUrl"),
                    "{error}"
                );
                assert_eq!(
                    fs::read_to_string(store.join("restore-signed/payload.txt")).unwrap(),
                    "2.0.0"
                );
            }
        }
        render_plugin(
            &mut context,
            &["apply-plan".into(), older, "--allow-downgrade".into()],
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(store.join("restore-signed/payload.txt")).unwrap(),
            "1.0.0"
        );
        let receipt = poem_plugins::install_receipt::read(&store.join("restore-signed"))
            .unwrap()
            .unwrap();
        assert_eq!(receipt.plugin_version, "1.0.0");
        let snapshot = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
        let mut policy = snapshot.policy;
        policy.keys.remove(&key_id);
        policy.revoked_keys.insert(key_id);
        poem_plugins::source_policy::save(&policy_path, &snapshot.revision, &policy).unwrap();
        assert!(
            render_plugin(
                &mut context,
                &["apply-plan".into(), newer, "--allow-downgrade".into()]
            )
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(store.join("restore-signed/payload.txt")).unwrap(),
            "1.0.0"
        );
        assert!(!crate::plugin_group_transaction::has_group_journal(&store).unwrap());
    }
    #[test]
    fn invalid_second_actual_package_preserves_both_old_packages_and_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, _) = fixture(temp.path());
        let lock =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        apply_plan(
            &mut context,
            &two_package_plan(temp.path(), "1.0.0", false),
            &lock,
        )
        .unwrap();
        let settings = crate::config::get_config_path_for_source(&context, None).unwrap();
        let old_settings = fs::read(&settings).unwrap();
        let old_index = fs::read(store.join("installed_plugins.json")).unwrap();
        let error = apply_plan(
            &mut context,
            &two_package_plan(temp.path(), "2.0.0", true),
            &lock,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("retained owned staging directories"));
        for id in ["alpha", "beta"] {
            assert_eq!(
                fs::read_to_string(store.join(id).join("payload.txt")).unwrap(),
                format!("{id}@1.0.0")
            );
        }
        assert_eq!(fs::read(settings).unwrap(), old_settings);
        assert_eq!(
            fs::read(store.join("installed_plugins.json")).unwrap(),
            old_index
        );
        assert!(!crate::plugin_group_transaction::has_group_journal(&store).unwrap());
    }
    #[test]
    fn revoked_old_package_can_be_replaced_but_surviving_revoked_sources_block_publication() {
        for unrelated in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let _env =
                crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
            let (mut context, store, _) = fixture(temp.path());
            let lock = poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock"))
                .unwrap();
            apply_plan(
                &mut context,
                &two_package_plan(temp.path(), "1.0.0", false),
                &lock,
            )
            .unwrap();
            let old = store.join("alpha");
            let hash = "a".repeat(64);
            poem_plugins::install_receipt::write(
                &old,
                "alpha",
                "1.0.0",
                &fingerprint_tree(&old).unwrap(),
                poem_plugins::install_receipt::Source::LocalArchive {
                    archive_sha256: hash.clone(),
                },
            )
            .unwrap();
            if unrelated {
                let other = store.join("unrelated");
                fs::create_dir(&other).unwrap();
                fs::write(
                    other.join("plugin.json"),
                    r#"{"id":"unrelated","version":"1.0.0"}"#,
                )
                .unwrap();
                poem_plugins::install_receipt::write(
                    &other,
                    "unrelated",
                    "1.0.0",
                    &fingerprint_tree(&other).unwrap(),
                    poem_plugins::install_receipt::Source::LocalArchive {
                        archive_sha256: hash.clone(),
                    },
                )
                .unwrap();
            }
            let policy_path = poem_plugins::source_policy::default_path();
            let before = poem_plugins::source_policy::snapshot(&policy_path).unwrap();
            let mut policy = before.policy;
            policy.revoked_packages.insert(hash);
            poem_plugins::source_policy::save(&policy_path, &before.revision, &policy).unwrap();
            assert!(verify_plugin_source(&context, &load_plugin_source(&old).unwrap()).is_err());
            let index_before = fs::read(store.join("installed_plugins.json")).unwrap();
            let settings_path = crate::config::get_config_path_for_source(&context, None).unwrap();
            let settings_before = fs::read(&settings_path).unwrap();
            let result = apply_plan(
                &mut context,
                &two_package_plan(temp.path(), "2.0.0", false),
                &lock,
            );
            if unrelated {
                assert!(result.is_err());
                assert_eq!(
                    fs::read_to_string(old.join("payload.txt")).unwrap(),
                    "alpha@1.0.0"
                );
                assert_eq!(
                    fs::read(store.join("installed_plugins.json")).unwrap(),
                    index_before
                );
                assert_eq!(fs::read(settings_path).unwrap(), settings_before);
            } else {
                result.unwrap();
                assert_eq!(
                    fs::read_to_string(old.join("payload.txt")).unwrap(),
                    "alpha@2.0.0"
                );
                verify_plugin_source(&context, &load_plugin_source(&old).unwrap()).unwrap();
            }
        }
    }

    #[test]
    fn applies_actual_toml_and_standalone_skill_with_stable_committed_identity() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, _) = fixture(temp.path());
        let toml = temp.path().join("toml-source");
        fs::create_dir(&toml).unwrap();
        fs::write(
            toml.join("plugin.toml"),
            "id = \"toml-plan\"\nversion = \"1.0.0\"\nentry = \"index.js\"\n",
        )
        .unwrap();
        fs::write(toml.join("index.js"), "export {};").unwrap();
        // An otherwise invalid directory basename must keep its source-derived
        // hash identity after staging and publication into a legal target name.
        let skill = temp.path().join("skill source with spaces");
        fs::create_dir(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            "---\nname: Human readable title\n---\nUse these actual instructions.\n",
        )
        .unwrap();
        let mut candidates = Vec::new();
        let mut roots = BTreeMap::new();
        let mut paths = BTreeMap::new();
        for directory in [&toml, &skill] {
            let actual = PluginDiscovery::discover_plugin_dir(directory).unwrap();
            let id = actual.manifest.id.clone();
            roots.insert(id.clone(), "*".to_string());
            paths.insert(id, directory.clone());
            candidates.push(poem_plugins::dependency_plan::CandidateInput {
                manifest: poem_plugins::dependency_plan::manifest_value_for_plan(&actual).unwrap(),
                source: directory.display().to_string(),
                sha256: fingerprint_tree(directory).unwrap(),
            });
        }
        let plan = poem_plugins::dependency_plan::plan(
            poem_plugins::dependency_plan::PlanInput { roots, candidates },
            plugin_host_version(),
        )
        .unwrap();
        let prepared = plan.packages.iter().map(|package| serde_json::json!({"source":{"kind":"directory","path":paths[&package.id]}})).collect::<Vec<_>>();
        let input = temp.path().join("apply-formats.json");
        fs::write(
            &input,
            serde_json::json!({"plan":plan,"prepared":prepared}).to_string(),
        )
        .unwrap();
        let lock =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        apply_plan(&mut context, &input, &lock).unwrap();
        for (id, source) in paths {
            let committed = PluginDiscovery::discover_plugin_dir(&store.join(&id)).unwrap();
            assert_eq!(committed.manifest.id, id);
            let original = PluginDiscovery::discover_plugin_dir(&source).unwrap();
            assert_eq!(
                poem_plugins::dependency_plan::manifest_value_for_plan(&committed).unwrap(),
                poem_plugins::dependency_plan::manifest_value_for_plan(&original).unwrap()
            );
        }
    }

    fn retained_app_plan(context: &CliContext, root: &Path) -> PathBuf {
        let source = root.join("retained-app-source");
        fs::create_dir(&source).unwrap();
        let manifest = serde_json::json!({"name":"retained-app","version":"1.0.0","dependencies":[{"name":"planned","version":"^1.0.0"}]});
        fs::write(source.join("plugin.json"), manifest.to_string()).unwrap();
        let plan = poem_plugins::dependency_plan::plan_with_installed(
            poem_plugins::dependency_plan::PlanInput {
                roots: BTreeMap::from([("retained-app".into(), "=1.0.0".into())]),
                candidates: vec![poem_plugins::dependency_plan::CandidateInput {
                    manifest,
                    source: source.display().to_string(),
                    sha256: fingerprint_tree(&source).unwrap(),
                }],
            },
            installed_candidates(context).unwrap(),
            plugin_host_version(),
        )
        .unwrap();
        assert_eq!(plan.version, 2);
        assert_eq!(plan.packages.len(), 1);
        assert_eq!(plan.retained.len(), 1);
        assert_eq!(plan.retained[0].id, "planned");
        let input = root.join("apply-retained.json");
        fs::write(&input,serde_json::json!({"plan":plan,"prepared":[{"source":{"kind":"directory","path":source}}]}).to_string()).unwrap();
        input
    }
    #[test]
    fn compatible_installed_dependency_is_retained_without_payload_receipt_or_index_rewrite() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
        let (mut context, store, input) = fixture(temp.path());
        let lock =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        apply_plan(&mut context, &input, &lock).unwrap();
        let original = PayloadFingerprint::capture(&store.join("planned")).unwrap();
        let old_index: Value =
            serde_json::from_slice(&fs::read(store.join("installed_plugins.json")).unwrap())
                .unwrap();
        let input = retained_app_plan(&context, temp.path());
        apply_plan(&mut context, &input, &lock).unwrap();
        assert_eq!(
            PayloadFingerprint::capture(&store.join("planned")).unwrap(),
            original
        );
        let index: Value =
            serde_json::from_slice(&fs::read(store.join("installed_plugins.json")).unwrap())
                .unwrap();
        assert_eq!(index["plugins"]["planned"], old_index["plugins"]["planned"]);
        assert!(store.join("retained-app/plugin.json").is_file());
    }
    #[test]
    fn same_version_retained_payload_or_receipt_change_rejects_before_publication() {
        for receipt_change in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let _env =
                crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", temp.path().join("config"));
            let (mut context, store, input) = fixture(temp.path());
            let lock = poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock"))
                .unwrap();
            apply_plan(&mut context, &input, &lock).unwrap();
            let input = retained_app_plan(&context, temp.path());
            if receipt_change {
                fs::write(
                    store
                        .join("planned")
                        .join(poem_plugins::install_receipt::FILE_NAME),
                    "{}",
                )
                .unwrap();
            } else {
                fs::write(
                    store.join("planned/new-payload.txt"),
                    "same version replacement",
                )
                .unwrap();
            }
            let before_index = fs::read(store.join("installed_plugins.json")).unwrap();
            let error = apply_plan(&mut context, &input, &lock)
                .unwrap_err()
                .to_string();
            assert!(error.contains("Retained package changed"), "{error}");
            assert!(!store.join("retained-app").exists());
            assert_eq!(
                fs::read(store.join("installed_plugins.json")).unwrap(),
                before_index
            );
        }
    }
}
