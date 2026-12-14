//! 插件发现与会话配置管理命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_plugins::{
    DiscoveredPlugin, PluginDiscovery, PluginManifest, compare_versions, parse_plugin_identifier,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

#[path = "plugin_index_revision.rs"]
pub(crate) mod index_revision;
#[path = "plugin_plan_apply.rs"]
mod plan_apply;
#[path = "plugin_plan_source.rs"]
mod plan_source;
#[path = "plugin_transaction.rs"]
mod transaction;

const MAX_PLUGIN_FILES: usize = poem_plugins::pvix::MAX_PVIX_FILES;
const MAX_PLUGIN_BYTES: u64 = poem_plugins::pvix::MAX_PVIX_BYTES;

/// Version of the shared execution host, identical in CLI and GUI consumers.
/// Startup recovery is serialized with every package mutation and refreshes settings.
pub fn recover_pending_transactions(context: &mut CliContext) -> Result<usize, CliError> {
    recover_pending_transactions_with_policy(context, false)
}
/// Explicit native management resolution; never used by automatic startup recovery.
pub fn recover_pending_transactions_with_policy(
    context: &mut CliContext,
    preserve_current_setting: bool,
) -> Result<usize, CliError> {
    if !plugin_recovery_pending(context) {
        return Ok(0);
    }
    require_plugin_write(context)?;
    let root = prepare_plugins_dir(context)?;
    let _lock = poem_plugins::persistence::exclusive_lock(&root.join(".plugin-store.lock"))
        .map_err(|reason| plugin_load_error("<recovery>", reason))?;
    let recovered = recover_store_transaction(&root, context, preserve_current_setting, &_lock)?;
    // A live writer may have finished while startup waited for its OS lock.
    crate::settings_path::reload_context_after_settings_commit(context)?;
    invalidate_plugin_runtime(context)?;
    Ok(recovered)
}
fn recover_store_transaction(
    root: &Path,
    context: &mut CliContext,
    preserve_current_setting: bool,
    held_lock: &File,
) -> Result<usize, CliError> {
    crate::plugin_repair_fence::ensure_clear(root)
        .map_err(|reason| plugin_load_error("<repair>", reason))?;
    if crate::plugin_group_transaction::has_group_journal(root)
        .map_err(|reason| plugin_load_error("<recovery>", reason))?
    {
        let settings = crate::config::get_config_path_for_source(context, None)?;
        crate::plugin_group_transaction::recover_with_held_lock(
            root,
            held_lock,
            Some(&settings),
            preserve_current_setting,
        )
        .map_err(|reason| plugin_load_error("<recovery>", reason))
    } else {
        transaction::recover_with_policy(root, context, preserve_current_setting)
    }
}
pub use transaction::{RecoveryRecord, RecoveryReport};
pub fn inspect_plugin_recovery(context: &CliContext) -> RecoveryReport {
    transaction::inspect(
        &crate::runtime::plugin_directory_for_runtime(context),
        crate::config::get_config_path_for_source(context, None)
            .ok()
            .as_deref(),
    )
}
pub fn plugin_recovery_pending(context: &CliContext) -> bool {
    transaction::pending(&crate::runtime::plugin_directory_for_runtime(context))
}
pub(crate) fn plugin_store_recovery_pending(root: &Path) -> bool {
    transaction::pending(root)
}
pub fn plugin_host_build_id() -> Option<&'static str> {
    option_env!("POEM_RUNTIME_BUILD_ID")
}
pub fn plugin_host_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRepairPlan {
    pub can_apply: bool,
    pub repair_id: Option<String>,
    pub review_token: Option<String>,
    pub reason: Option<String>,
    pub preview: Option<crate::plugin_legacy_repair::RepairPreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reapproval: Option<crate::plugin_repair_archive::ReapprovalReview>,
}
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRepairResult {
    pub repair_id: String,
    pub completed: bool,
    pub historical: bool,
    pub journal_count: usize,
    pub evidence_directory: PathBuf,
}
fn existing_repair_lock(root: &Path) -> Result<File, CliError> {
    let path = crate::plugin_legacy_repair::checked(&root.join(".plugin-store.lock"))
        .map_err(|reason| plugin_load_error("<repair>", reason.into()))?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| file_error(&path, &t("cli.plugin.openRepairLock"), error))?;
    file.try_lock()
        .map_err(|_| plugin_load_error("<repair>", t("cli.plugin.storeBusy")))?;
    Ok(file)
}
/// Trusted native management only; never an iframe host method.
pub fn preview_legacy_plugin_repair(context: &CliContext) -> Result<PluginRepairPlan, CliError> {
    let root = crate::runtime::plugin_directory_for_runtime(context);
    let settings = crate::config::get_config_path_for_source(context, None)?;
    let fence = crate::plugin_repair_fence::inspect(&root, &context.workspace_root)
        .map_err(|reason| plugin_load_error("<repair>", reason))?;
    let mut reapproval = None;
    let (preview, repair_id, token, reason) = if let Some(fence) = fence {
        let lock = existing_repair_lock(&root)?;
        match crate::plugin_repair_archive::verify_current_with_held_lock(
            &root,
            &context.workspace_root,
            Some(&settings),
            &fence,
            &lock,
        ) {
            Ok(preview) => (
                Some(preview),
                Some(fence.repair_id),
                Some(fence.review_token),
                None,
            ),
            Err(reason) => {
                if reason == "repair_current_state_changed"
                    || reason == "repair_requires_latest_approval"
                {
                    reapproval = Some(
                        crate::plugin_repair_archive::reapproval_review_with_held_lock(
                            &root,
                            &context.workspace_root,
                            Some(&settings),
                            &fence,
                            &lock,
                        )
                        .map_err(|reason| plugin_load_error("<repair>", reason))?,
                    );
                    let token = reapproval.as_ref().map(|r| r.management_token.clone());
                    (None, Some(fence.repair_id), token, None)
                } else {
                    (None, Some(fence.repair_id), None, Some(reason))
                }
            }
        }
    } else {
        let preview = crate::plugin_legacy_repair::preview(context);
        let token = preview.review_token.clone();
        (Some(preview), None, token, None)
    };
    let ready = reason.is_none()
        && (preview
            .as_ref()
            .is_some_and(|preview| preview.current_state_consistent)
            || reapproval.is_some());
    Ok(PluginRepairPlan {
        can_apply: ready && context.allow_write,
        repair_id,
        review_token: token,
        reason: if !context.allow_write {
            Some("plugin_write_denied".into())
        } else {
            reason
        },
        preview,
        reapproval,
    })
}
/// Explicitly approved keep-current repair. It archives recovery evidence and
/// changes no package, installed-index or enabled-setting value.
pub fn apply_legacy_plugin_repair(
    context: &mut CliContext,
    review_token: &str,
    confirm_keep_current: bool,
) -> Result<PluginRepairResult, CliError> {
    if !confirm_keep_current {
        return Err(CliError::InvalidInput {
            reason: t("cli.plugin.confirmKeepCurrentRequired"),
        });
    }
    require_plugin_write(context)?;
    if review_token.len() != 64
        || !review_token
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(CliError::InvalidInput {
            reason: t("cli.plugin.invalidRepairReviewToken"),
        });
    }
    let root = crate::plugin_legacy_repair::checked(&crate::runtime::plugin_directory_for_runtime(
        context,
    ))
    .map_err(|reason| plugin_load_error("<repair>", reason.into()))?;
    let lock = existing_repair_lock(&root)?;
    let settings = crate::config::get_config_path_for_source(context, None)?;
    let error = |reason: String| plugin_load_error("<repair>", reason);
    let fence = if let Some(fence) =
        crate::plugin_repair_fence::inspect(&root, &context.workspace_root).map_err(error)?
    {
        if review_token == fence.review_token {
            crate::plugin_repair_archive::complete_with_held_lock(
                &root,
                &context.workspace_root,
                Some(&settings),
                &fence,
                review_token,
                &lock,
            )
            .map_err(error)?;
        } else {
            crate::plugin_repair_archive::reapprove_with_held_lock(
                &root,
                &context.workspace_root,
                Some(&settings),
                &fence,
                review_token,
                confirm_keep_current,
                &lock,
            )
            .map_err(error)?;
        }
        fence
    } else {
        let preview = crate::plugin_legacy_repair::preview_with_held_lock(
            &root,
            &context.workspace_root,
            Some(&settings),
            &lock,
        );
        if !preview.current_state_consistent
            || preview.review_token.as_deref() != Some(review_token)
        {
            if let Some(fence) = crate::plugin_repair_archive::completed_for_review_with_held_lock(
                &root,
                &context.workspace_root,
                Some(&settings),
                review_token,
                &lock,
            )
            .map_err(error)?
            {
                return Ok(PluginRepairResult {
                    repair_id: fence.repair_id.clone(),
                    completed: true,
                    historical: true,
                    journal_count: fence.journals.len(),
                    evidence_directory: fence.evidence_directory(&root),
                });
            }
            return Err(error("repair_preview_changed_or_not_ready".into()));
        }
        let ids = preview
            .records
            .iter()
            .flat_map(|record| record.settings_revisions.keys().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let settings_guard = if ids.is_empty() {
            None
        } else {
            Some(
                poem_config::commands::PluginSettingsBatchGuard::lock(&settings, &ids)
                    .map_err(|_| error("repair_settings_lock_unavailable".into()))?,
            )
        };
        let fence = crate::plugin_repair_archive::stage_with_held_lock(
            &root,
            &context.workspace_root,
            Some(&settings),
            review_token,
            &lock,
        )
        .map_err(error)?;
        crate::plugin_repair_fence::create_with_held_lock(
            &root,
            &context.workspace_root,
            &lock,
            &fence,
        )
        .map_err(error)?;
        crate::plugin_repair_archive::complete_with_guards(
            &root,
            &context.workspace_root,
            Some(&settings),
            &fence,
            review_token,
            &lock,
            settings_guard.as_ref(),
        )
        .map_err(error)?;
        fence
    };
    invalidate_plugin_runtime(context)?;
    Ok(PluginRepairResult {
        repair_id: fence.repair_id.clone(),
        completed: true,
        historical: false,
        journal_count: fence.journals.len(),
        evidence_directory: fence.evidence_directory(&root),
    })
}

/// Capture actual installed package identities and content for dependency planning.
/// The apply path revalidates these snapshots before publishing a transaction.
pub fn plugin_plan_installed_candidates(
    context: &CliContext,
) -> Result<Vec<poem_plugins::dependency_plan::InstalledCandidateInput>, CliError> {
    plan_apply::installed_candidates(context)
}

/// 插件信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    /// 插件名称。
    pub name: String,
    /// 插件版本。
    pub version: String,
    /// 插件状态。
    pub status: PluginStatus,
    /// 插件描述。
    pub description: String,
}

/// 插件状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStatus {
    /// 已激活。
    Active,
    /// 已禁用。
    Disabled,
    /// 错误。
    Error,
}

impl PluginStatus {
    /// 返回状态标签。
    pub fn label(self) -> &'static str {
        match self {
            PluginStatus::Active => "active",
            PluginStatus::Disabled => "disabled",
            PluginStatus::Error => "error",
        }
    }
}

/// 运行插件管理命令。
pub fn render_plugin(context: &mut CliContext, args: &[String]) -> Result<String, CliError> {
    render_plugin_with_origin(context, args, None, None)
}
struct VerifiedMarketplaceCommit<'a> {
    proof: &'a poem_plugins::artifact_verification::VerifiedArtifact,
    bytes: &'a [u8],
    source_url: &'a str,
    policy_path: &'a Path,
    prepared: DiscoveredPlugin,
    fingerprint: String,
}
impl VerifiedMarketplaceCommit<'_> {
    fn check(&self) -> Result<poem_plugins::install_receipt::Source, String> {
        let fresh = PluginDiscovery::discover_plugin_dir(&self.prepared.root_dir)
            .map_err(|e| e.to_string())?;
        if fresh.manifest != self.prepared.manifest
            || plugin_content_fingerprint(&self.prepared.root_dir).map_err(|e| e.to_string())?
                != self.fingerprint
        {
            return Err(t("cli.plugin.marketplaceExtractionChanged"));
        }
        self.proof.recheck(
            self.bytes,
            &fresh.manifest.id,
            &fresh.manifest.version,
            self.source_url,
            self.policy_path,
        )
    }
}
/// Native host entry that accepts cryptographic proof, never a caller-asserted
/// receipt label. Re-extract archive bytes internally so staged content cannot
/// acquire the signature provenance of an unrelated directory.
pub fn render_verified_marketplace_install(
    context: &mut CliContext,
    proof: &poem_plugins::artifact_verification::VerifiedArtifact,
    bytes: &[u8],
    source_url: &str,
    policy_path: &Path,
) -> Result<String, CliError> {
    proof
        .recheck(
            bytes,
            proof.plugin_id(),
            proof.plugin_version(),
            source_url,
            policy_path,
        )
        .map_err(|e| plugin_load_error("<marketplace>", e))?;
    let payload =
        tempfile::tempdir().map_err(|e| plugin_load_error("<marketplace>", e.to_string()))?;
    let root =
        poem_plugins::artifact_verification::extract_marketplace_archive(bytes, payload.path())
            .map_err(|e| plugin_load_error("<marketplace>", e))?;
    let prepared = PluginDiscovery::discover_plugin_dir(&root)
        .map_err(|e| plugin_load_error("<marketplace>", e.to_string()))?;
    let fingerprint = plugin_content_fingerprint(&root)?;
    let verified = VerifiedMarketplaceCommit {
        proof,
        bytes,
        source_url,
        policy_path,
        prepared,
        fingerprint,
    };
    let source = verified
        .check()
        .map_err(|e| plugin_load_error("<marketplace>", e))?;
    let args = vec!["install".to_string(), root.display().to_string()];
    render_plugin_with_origin(context, &args, Some(source), Some(&verified))
}
fn render_plugin_with_origin(
    context: &mut CliContext,
    args: &[String],
    origin: Option<poem_plugins::install_receipt::Source>,
    verified: Option<&VerifiedMarketplaceCommit<'_>>,
) -> Result<String, CliError> {
    render_plugin_with_origin_checked(context, args, origin, verified, &|| Ok(()))
}
/// Toggle-only host entry. The authority callback must be non-interactive and
/// safe to call while the cooperative store/settings locks are held.
pub fn render_plugin_toggle_checked(
    context: &mut CliContext,
    id: &str,
    enabled: bool,
    check: impl Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    let args = vec![
        if enabled {
            "enable".into()
        } else {
            "disable".into()
        },
        id.into(),
    ];
    render_plugin_with_origin_checked(context, &args, None, None, &check)
}
/// Removal uses the same non-interactive authority contract as toggles.
/// If authority is lost after an earlier transaction phase, the durable
/// journal remains available for trusted recovery rather than replaying work.
pub fn render_plugin_remove_checked(
    context: &mut CliContext,
    id: &str,
    check: impl Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    render_plugin_remove_with_data_checked(
        context,
        id,
        poem_plugins::plugin_settings::DataDisposition::Keep,
        check,
    )
}
/// Like [`render_plugin_remove_checked`], with the user's choice for the plugin's own data.
pub fn render_plugin_remove_with_data_checked(
    context: &mut CliContext,
    id: &str,
    data: poem_plugins::plugin_settings::DataDisposition,
    check: impl Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    let flag = match data {
        poem_plugins::plugin_settings::DataDisposition::Keep => "--keep-data",
        poem_plugins::plugin_settings::DataDisposition::Purge => "--purge-data",
    };
    render_plugin_with_origin_checked(
        context,
        &["remove".into(), id.into(), flag.into()],
        None,
        None,
        &check,
    )
}
pub fn render_plugin_install_checked(
    context: &mut CliContext,
    source: &Path,
    check: impl Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    render_plugin_with_origin_checked(
        context,
        &["install".into(), source.display().to_string()],
        None,
        None,
        &check,
    )
}
fn render_plugin_with_origin_checked(
    context: &mut CliContext,
    args: &[String],
    origin: Option<poem_plugins::install_receipt::Source>,
    verified: Option<&VerifiedMarketplaceCommit<'_>>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    check().map_err(|error| plugin_load_error("<authority>", error))?;
    // An OS file lock coordinates CLI and GUI, and is automatically released
    // after a crash. Never hold it while requesting interactive approval.
    let _store_lock = if args.first().is_some_and(|action| {
        matches!(
            action.as_str(),
            "install"
                | "import"
                | "migrate"
                | "update"
                | "remove"
                | "uninstall"
                | "enable"
                | "disable"
                | "recover"
                | "apply-plan"
        )
    }) {
        require_plugin_write(context)?;
        let store = prepare_plugins_dir(context)?;
        let path = store.join(".plugin-store.lock");
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(plugin_load_error("<store>", t("cli.plugin.lockSymlink")));
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| file_error(&path, &t("cli.plugin.openStoreLock"), error))?;
        file.try_lock().map_err(|error| {
            plugin_load_error(
                "<store>",
                t_with_params(
                    "cli.plugin.transactionActive",
                    &[("error", error.to_string().as_str())],
                ),
            )
        })?;
        Some(file)
    } else {
        None
    };
    if let Some(held_lock) = &_store_lock {
        let recovered = recover_store_transaction(
            &prepare_plugins_dir(context)?,
            context,
            args == ["recover", "--preserve-current-setting"],
            held_lock,
        )?;
        if recovered > 0 {
            crate::settings_path::reload_context_after_settings_commit(context)?;
            invalidate_plugin_runtime(context)?;
        }
    }
    // Match source-policy writers' persistent lock inode; hold through staging,
    // receipt publication, package rename and settings commit under the store lock.
    let _policy_lock = verified
        .map(|binding| {
            poem_plugins::persistence::exclusive_lock(&binding.policy_path.with_extension("lock"))
        })
        .transpose()
        .map_err(|e| plugin_load_error("<source-policy>", e))?;
    if let Some(binding) = verified {
        binding
            .check()
            .map_err(|e| plugin_load_error("<marketplace>", e))?;
    }
    match args {
        [action] if action=="build-info"=>Ok(serde_json::json!({"hostVersion":plugin_host_version(),"buildId":plugin_host_build_id(),"workspace":context.workspace_root}).to_string()),
        [action, option] if action=="recover" && option=="--preserve-current-setting"=>Ok(t("cli.plugin.rollbackPreserved")),
        [action] if action=="recover"=>Ok(t("cli.plugin.transactionsRecovered")),
        [] => render_plugin_list(context),
        [action] if action == "list" => render_plugin_list(context),
        [action] if action == "migrate" => {
            let failures = migrate_enabled_plugin_snapshots(context);
            Ok(format!("plugin: snapshot migration\nstatus={}\n{}", if failures.is_empty() { "complete" } else { "partial" }, failures.join("\n")))
        },
        [action, source] if action == "inspect" || action == "validate" => {
            let source = Path::new(source);
            if source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(poem_plugins::pvix::PVIX_EXTENSION)) {
                let inspection = poem_plugins::pvix::inspect_archive(source).map_err(|error| CliError::InvalidInput { reason: error.to_string() })?;
                let host_version = plugin_host_version();
                let incompatibility = inspection.manifest.min_host_version.as_ref().filter(|minimum| compare_versions(host_version,minimum)==std::cmp::Ordering::Less).map(|minimum|t_with_params("cli.plugin.hostRequires", &[("minimum", minimum.to_string().as_str()), ("hostVersion", host_version.to_string().as_str())]))
                    .or_else(||inspection.manifest.required_capabilities.iter().find(|capability|!poem_plugins::host_contract::supports(capability)).map(|capability|t_with_params("cli.plugin.unsupportedCapability", &[("capability", capability.as_str())])));
                let mut report=serde_json::to_value(&inspection).map_err(|error|CliError::InvalidInput{reason:error.to_string()})?;
                report["host_version"]=host_version.into();
                report["host_compatibility"]=serde_json::json!({"compatible":incompatibility.is_none(),"diagnostic":incompatibility});
                serde_json::to_string_pretty(&report).map_err(|error| CliError::InvalidInput { reason: error.to_string() })
            } else {
                let plugin = load_plugin_source(source)?;
                serde_json::to_string_pretty(&poem_plugins::service::inspect_plugin(&plugin, crate::plugin::plugin_host_version()))
                    .map_err(|error| CliError::InvalidInput { reason: error.to_string() })
            }
        }
        [action, source] if action == "plan-source" => plan_source::inspect_source(Path::new(source)),
        [action, source] if action == "plan" => {
            let file=File::open(source).map_err(|error|file_error(Path::new(source),&t("cli.plugin.readCatalog"),error))?;
            let mut bytes=Vec::new();file.take(2*1024*1024+1).read_to_end(&mut bytes).map_err(|error|file_error(Path::new(source),&t("cli.plugin.readCatalog"),error))?;
            if bytes.len()>2*1024*1024{return Err(CliError::InvalidInput{reason:t("cli.plugin.catalogTooLarge")});}
            let input=serde_json::from_slice::<poem_plugins::dependency_plan::PlanInput>(&bytes).map_err(|error|CliError::InvalidInput{reason:t_with_params("cli.plugin.invalidCatalog", &[("error", error.to_string().as_str())])})?;
            let plan=poem_plugins::dependency_plan::plan(input,plugin_host_version()).map_err(|reason|CliError::InvalidInput{reason})?;
            serde_json::to_string_pretty(&plan).map_err(|error|CliError::InvalidInput{reason:error.to_string()})
        }
        [action, source] if action == "verify-plan" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields, rename_all="camelCase")]
            struct VerificationInput {
                plan: poem_plugins::dependency_plan::DependencyPlan,
                prepared_manifests: Vec<Value>,
            }
            let file = File::open(source).map_err(|error| file_error(Path::new(source), &t("cli.plugin.readVerificationInput"), error))?;
            let mut bytes = Vec::new();
            file.take(4*1024*1024+1).read_to_end(&mut bytes).map_err(|error| file_error(Path::new(source), &t("cli.plugin.readVerificationInput"), error))?;
            if bytes.len() > 4*1024*1024 { return Err(CliError::InvalidInput { reason:t("cli.plugin.verificationInputTooLarge") }); }
            let input: VerificationInput = serde_json::from_slice(&bytes).map_err(|error| CliError::InvalidInput { reason:t_with_params("cli.plugin.invalidVerificationInput", &[("error", error.to_string().as_str())]) })?;
            if plugin_recovery_pending(context) { return Err(CliError::InvalidInput { reason:t("cli.plugin.storeNeedsRecovery").into() }); }
            let installed = crate::runtime::plugin_discovery_report_for_runtime(context)?;
            if !installed.diagnostics.is_empty() {
                let diagnostics = serde_json::to_string(&installed.diagnostics).map_err(|error| CliError::InvalidInput { reason:error.to_string() })?;
                return Err(CliError::InvalidInput { reason:t_with_params("cli.plugin.discoveryIncomplete", &[("diagnostics", diagnostics.as_str())]) });
            }
            let manifests = installed.plugins.into_iter().map(|plugin| plugin.manifest).collect::<Vec<_>>();
            let order = poem_plugins::dependency_plan::verify_manifest_set(&input.plan, &input.prepared_manifests, &manifests, plugin_host_version())
                .map_err(|reason| CliError::InvalidInput { reason })?;
            Ok(serde_json::json!({"manifestSetValid":true,"artifactVerificationComplete":false,"readyToApply":false,"finalDependencyOrder":order,"planSha256":input.plan.plan_sha256}).to_string())
        }
        [action, source] if action == "apply-plan" => {
            let held_lock = _store_lock.as_ref().ok_or_else(|| plugin_load_error("<plan>", t("cli.plugin.planApplyNeedsLock")))?;
            plan_apply::apply_plan(context, Path::new(source), held_lock)
        }
        [action, source, flag] if action == "apply-plan" && flag == "--allow-downgrade" => {
            let held_lock = _store_lock.as_ref().ok_or_else(|| plugin_load_error("<plan>", t("cli.plugin.planApplyNeedsLock")))?;
            plan_apply::apply_plan_with_options(context, Path::new(source), held_lock, true)
        }
        [action, plugin_id] if action=="provenance" => {
            let installed=crate::runtime::discover_plugins_for_runtime(context)?;let plugin=unique_installed_plugin(&installed,plugin_id)?;
            serde_json::to_string_pretty(&inspect_plugin_provenance(context,plugin)?).map_err(|error|CliError::InvalidInput{reason:error.to_string()})
        }
        [action, plugin_id] if action == "doctor" => {
            let installed = crate::runtime::discover_plugins_for_runtime(context)?;
            let plugin = unique_installed_plugin(&installed, plugin_id)?;
            let mut inspection = poem_plugins::service::inspect_plugin(plugin, crate::plugin::plugin_host_version());
            let manifests = installed.iter().map(|plugin| &plugin.manifest).collect::<Vec<_>>();
            let graph = poem_plugins::dependency_graph::resolve(&manifests, None, plugin_host_version());
            let enabled = installed.iter().filter(|candidate| context.runtime_config.project.enabled_plugins.iter().any(|id| {
                id == &candidate.manifest.id || candidate.root_dir.file_name().and_then(|name|name.to_str()).filter(|name|name.contains('@')).is_some_and(|source|id==source)
            })).map(|candidate|candidate.manifest.id.clone()).collect::<std::collections::BTreeSet<_>>();
            let activation_graph = poem_plugins::dependency_graph::resolve(&manifests, Some(&enabled), plugin_host_version());
            for message in activation_graph.optional_diagnostics.get(&plugin.manifest.id).into_iter().flatten() {
                inspection.preflight.checks.push(poem_plugins::preflight::PreflightCheck {
                    code:"dependencies.optional".into(),status:"warning".into(),message:message.clone(),
                    remediation:Some(t("cli.plugin.optionalProviderRemediation")),
                });
            }
            if let Some(reason) = graph.blocked.get(&plugin.manifest.id) {
                inspection.preflight.ready = false;
                inspection.preflight.checks.push(poem_plugins::preflight::PreflightCheck {
                    code: "dependencies.admission".into(), status: "error".into(), message: reason.clone(),
                    remediation: Some(t("cli.plugin.dependencyAdmissionRemediation")),
                });
            }
            serde_json::to_string_pretty(&inspection)
                .map_err(|error| CliError::InvalidInput { reason: error.to_string() })
        }
        [action, plugin_id] if action == "enable" => set_plugin_enabled(context, plugin_id, true,check),
        [action, plugin_id] if action == "disable" => set_plugin_enabled(context, plugin_id, false,check),
        [action, id] if action == "import" => import_plugin(context, id),
        [action, source] if action == "install" => install_plugin_with_source(context, Path::new(source),origin,verified,check),
        [action, source] if action == "package" => package_plugin(Path::new(source), None),
        [action, source, output] if action == "package" => package_plugin(Path::new(source), Some(Path::new(output))),
        [action, id, version, source] if action == "package-mcp" => package_mcp_plugin(id, version, Path::new(source), None),
        [action, id, version, source, output] if action == "package-mcp" => package_mcp_plugin(id, version, Path::new(source), Some(Path::new(output))),
        [action, plugin_id, source] if action == "update" => {
            update_plugin_with_source(context, plugin_id, Path::new(source),origin,verified,check)
        }
        [action, plugin_id] if action == "remove" || action == "uninstall" => {
            remove_plugin(context, plugin_id, poem_plugins::plugin_settings::DataDisposition::Keep, check)
        }
        [action, plugin_id, flag] if (action == "remove" || action == "uninstall") && matches!(flag.as_str(), "--keep-data" | "--purge-data") => {
            let disposition = if flag == "--purge-data" {
                poem_plugins::plugin_settings::DataDisposition::Purge
            } else {
                poem_plugins::plugin_settings::DataDisposition::Keep
            };
            remove_plugin(context, plugin_id, disposition, check)
        }
        [action]
            if matches!(
                action.as_str(),
                "enable" | "disable" | "install" | "update" | "remove" | "uninstall"
            ) =>
        {
            let required = if action == "update" {
                t("cli.plugin.requiredIdAndSource")
            } else if action == "install" {
                t("cli.plugin.requiredSourceDir")
            } else {
                t("cli.plugin.requiredId")
            };
            Err(CliError::InvalidInput {
                reason: t_with_params("cli.plugin.actionRequires", &[("action", action.as_str()), ("required", required.as_str())]),
            })
        }
        [action, _] if action == "update" => Err(CliError::InvalidInput {
            reason: t("cli.plugin.updateRequiresIdAndSource"),
        }),
        _ => Err(CliError::InvalidInput {
            reason: "usage: plugin [list|provenance <id>|plan <catalog.json>|plan-source <directory-or-pvix>|verify-plan <input.json>|apply-plan <input.json>|inspect <directory-or-pvix>|validate <directory-or-pvix>|doctor <id>|migrate|enable <id>|disable <id>|package <directory> [output.pvix]|package-mcp <id> <version> <directory> [output.pvix]|import <id>|install <directory-or-pvix>|update <id> <directory-or-pvix>|remove <id>]".to_string(),
        }),
    }
}

/// 列出真实发现的插件和当前运行时启用状态。
pub fn render_plugin_list(context: &CliContext) -> Result<String, CliError> {
    let report = crate::runtime::plugin_discovery_report_for_runtime(context)?;
    let mut discovered = report.plugins;
    discovered.sort_by(|left, right| left.manifest.id.cmp(&right.manifest.id));
    let mut lines = vec![
        "plugins:".to_string(),
        format!("discovered={}", discovered.len()),
        format!(
            "enabled={}",
            context.runtime_config.project.enabled_plugins.len()
        ),
    ];
    if discovered.is_empty() {
        lines.push(t("cli.plugin.empty"));
    }
    for diagnostic in report.diagnostics {
        lines.push(format!(
            "invalid_plugin: {} reason={}",
            diagnostic.path.display(),
            diagnostic.message
        ));
    }
    for plugin in discovered {
        let inspection =
            poem_plugins::service::inspect_plugin(&plugin, crate::plugin::plugin_host_version());
        let enabled = context
            .runtime_config
            .project
            .enabled_plugins
            .iter()
            .any(|id| id == &plugin.manifest.id);
        lines.push(format!(
            "plugin: {} version={} status={} path={}",
            plugin.manifest.id,
            plugin.manifest.version,
            if plugin
                .manifest
                .validate_host_compatibility(plugin_host_version())
                .is_err()
            {
                "incompatible"
            } else if enabled {
                "active"
            } else {
                "disabled"
            },
            plugin.root_dir.display()
        ));
        lines.push(format!(
            "runtime={:?} skills={} commands={} tools={} executable_ready={}",
            inspection.runtime,
            inspection.skills.len(),
            inspection.commands.len(),
            inspection.tools.len(),
            inspection.executable_ready
        ));
        for diagnostic in inspection.diagnostics {
            lines.push(t_with_params(
                "cli.plugin.diagnostic",
                &[("diagnostic", diagnostic.to_string().as_str())],
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// 渲染插件详情边界。
///
/// `context` 是 CLI 上下文。
pub fn render_plugin_details(context: &CliContext) -> Result<String, CliError> {
    render_plugin_list(context)
}

fn install_plugin_with_source(
    context: &mut CliContext,
    source: &Path,
    origin: Option<poem_plugins::install_receipt::Source>,
    verified: Option<&VerifiedMarketplaceCommit<'_>>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    check().map_err(|error| plugin_load_error("<install>", error))?;
    require_plugin_write(context)?;
    if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(poem_plugins::pvix::PVIX_EXTENSION))
    {
        let temp = tempfile::tempdir()
            .map_err(|error| file_error(source, &t("cli.plugin.createPvixDir"), error))?;
        let checked_archive = poem_plugins::source_policy::checked_archive_copy(source)
            .map_err(|reason| plugin_load_error("<source-policy>", reason))?;
        poem_plugins::pvix::extract_archive(checked_archive.path(), temp.path())
            .map_err(|error| plugin_load_error("<pvix>", error.to_string()))?;
        let origin = poem_plugins::install_receipt::Source::LocalArchive {
            archive_sha256: archive_digest(checked_archive.path())?,
        };
        return install_plugin_with_source(context, temp.path(), Some(origin), verified, check);
    }
    let installed = crate::runtime::discover_plugins_for_runtime(context)?;
    let source_plugin = load_plugin_source(source)?;
    ensure_unique_plugin_id(&installed, &source_plugin.manifest.id, true)?;
    // Local installation is idempotent. Reuse the full update transaction for
    // exactly one managed installation, preserving enable state and rollback.
    // update_plugin still rejects downgrades and refuses external/read-only roots.
    let plugins_dir = prepare_plugins_dir(context)?;
    // An older copy kept in a legacy (per-workspace) directory cannot be updated in place: the
    // update transaction only works inside the active store. Install the new version into the
    // active store instead and retire the legacy copy afterwards, so an overwrite install
    // never needs an uninstall first and never leaves two versions behind.
    let mut legacy_copy: Option<(PathBuf, String)> = None;
    if let Some(existing) = installed
        .iter()
        .find(|plugin| plugin.manifest.id == source_plugin.manifest.id)
    {
        if ensure_managed_plugin_path(&plugins_dir, existing).is_ok() {
            return update_plugin_with_source(
                context,
                &source_plugin.manifest.id,
                source,
                origin,
                verified,
                check,
            );
        }
        if compare_versions(&source_plugin.manifest.version, &existing.manifest.version)
            == std::cmp::Ordering::Less
        {
            return Err(plugin_load_error(
                &source_plugin.manifest.id,
                t_with_params(
                    "cli.plugin.wouldDowngrade",
                    &[
                        ("current", existing.manifest.version.to_string().as_str()),
                        (
                            "source",
                            source_plugin.manifest.version.to_string().as_str(),
                        ),
                    ],
                ),
            ));
        }
        legacy_copy = Some((
            existing.root_dir.clone(),
            existing.manifest.version.to_string(),
        ));
    }
    let installed_for_deps: Vec<_> = installed
        .iter()
        .filter(|plugin| plugin.manifest.id != source_plugin.manifest.id)
        .cloned()
        .collect();
    validate_dependencies(&source_plugin.manifest, &installed_for_deps, None)?;

    let target_name = validated_target_name(&source_plugin.manifest.id)?;
    let target = plugins_dir.join(target_name);
    // A damaged installation with no readable manifest cannot be selected for
    // update. Preserve it as a recovery directory before replacing its files.
    let damaged = if target.exists() {
        let metadata = fs::symlink_metadata(&target)
            .map_err(|error| file_error(&target, &t("cli.plugin.inspectTarget"), error))?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || PluginDiscovery::discover_plugin_dir(&target).is_ok()
        {
            return Err(plugin_load_error(
                &source_plugin.manifest.id,
                t_with_params(
                    "cli.plugin.targetExists",
                    &[("path", target.display().to_string().as_str())],
                ),
            ));
        }
        Some(recovery_path(
            &plugins_dir,
            &source_plugin.manifest.id,
            "damaged",
        )?)
    } else {
        None
    };

    let (staging, fingerprint) = stage_plugin_copy(&source_plugin, &plugins_dir)?;
    write_install_receipt(&staging, &source_plugin, &fingerprint, origin, verified)?;
    let rollback_path = damaged.clone().unwrap_or(recovery_path(
        &plugins_dir,
        &source_plugin.manifest.id,
        "install-original",
    )?);
    let journal = transaction::Journal::mutation(
        context,
        &plugins_dir,
        &source_plugin.manifest.id,
        &target,
        &rollback_path,
        &staging,
        true,
    )?;
    transaction::checkpoint("install-prepared");
    check().map_err(|error| plugin_load_error(&source_plugin.manifest.id, error))?;
    if let Some(recovery) = &damaged {
        if let Err(error) = fs::rename(&target, recovery) {
            cleanup_staging(&staging);
            return Err(file_error(&target, &t("cli.plugin.preserveDamaged"), error));
        }
    }
    check().map_err(|error| plugin_load_error(&source_plugin.manifest.id, error))?;
    if let Err(error) = fs::rename(&staging, &target) {
        cleanup_staging(&staging);
        if let Some(recovery) = &damaged {
            fs::rename(recovery, &target).map_err(|restore| {
                file_error(&target, &t("cli.plugin.restoreDamagedAfterCommit"), restore)
            })?;
        }
        return Err(file_error(&target, &t("cli.plugin.commitInstall"), error));
    }

    transaction::checkpoint("install-files");
    if let Err(error) = journal.write_enabled_checked(context, true, check) {
        let recovery = recovery_path(&plugins_dir, &source_plugin.manifest.id, "config-failed")?;
        let rollback = fs::rename(&target, &recovery).and_then(|()| {
            if let Some(previous) = &damaged {
                fs::rename(previous, &target)?;
            }
            Ok(())
        });
        return Err(plugin_load_error(
            &source_plugin.manifest.id,
            match rollback {
                Ok(()) => t_with_params(
                    "cli.plugin.recoveredAfterEnableFailure",
                    &[
                        ("path", recovery.display().to_string().as_str()),
                        ("error", error.to_string().as_str()),
                    ],
                ),
                Err(rollback_error) => t_with_params(
                    "cli.plugin.enableRollbackFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        ("rollback_error", rollback_error.to_string().as_str()),
                    ],
                ),
            },
        ));
    }

    transaction::checkpoint("install-config");
    check().map_err(|error| plugin_load_error(&source_plugin.manifest.id, error))?;
    journal.commit()?;
    // After the commit, so a rolled-back install never touches data. Data kept by an earlier
    // removal is found again here (the directory is named after the plugin id); switches that
    // widen what the plugin may do are forced off rather than silently restored.
    let reinstall = reinstall_data_report(&source_plugin.manifest.id);
    let replaced = match legacy_copy {
        Some((old_root, old_version)) => {
            // Stop the old host first (it holds its executable open), then move the old copy
            // aside. A failure is reported, not fatal: the new version is already active.
            let _ = retire_plugin_hosts(context, &source_plugin.manifest.id);
            let moved = recovery_path(
                &plugins_dir,
                &source_plugin.manifest.id,
                &format!("replaced-v{old_version}"),
            )
            .and_then(|recovery| {
                fs::rename(&old_root, &recovery)
                    .map(|()| recovery)
                    .map_err(|error| {
                        file_error(&old_root, &t("cli.plugin.preserveBeforeUpdate"), error)
                    })
            });
            match moved {
                Ok(recovery) => format!(
                    "\nreplaced_version={old_version}\nrecovery_path={}",
                    recovery.display()
                ),
                Err(error) => format!(
                    "\nreplaced_version={old_version}\nwarning=old copy at {} was not removed: {error}",
                    old_root.display()
                ),
            }
        }
        None => String::new(),
    };
    Ok(format!(
        "plugin: installed\nid={}\nversion={}\nstatus=active\nenabled=true\nexecution=not_started_by_install\npath={}\nsha256={}\napply_boundary=next_query{replaced}{reinstall}",
        source_plugin.manifest.id,
        source_plugin.manifest.version,
        target.display(),
        fingerprint
    ))
}

/// Output lines describing earlier plugin data that a (re)install found. Empty for a first install.
fn reinstall_data_report(plugin_id: &str) -> String {
    let scan = poem_plugins::plugin_settings::prepare_reinstall(plugin_id);
    if !scan.has_data {
        return String::new();
    }
    let mut lines = vec!["\nplugin_data=found_from_earlier_install".to_string()];
    if scan.has_settings {
        lines.push("plugin_settings=restored".to_string());
    }
    if !scan.reset_keys.is_empty() {
        lines.push(format!(
            "plugin_settings_reset_to_off={}",
            scan.reset_keys.join(",")
        ));
    }
    if let Some(error) = scan.unreadable {
        lines.push(format!("plugin_settings_unreadable={error}"));
    }
    lines.join("\n")
}

/// Adopt an indexed/external package by copying it; never mutate its owner's cache.
fn import_plugin(context: &mut CliContext, id: &str) -> Result<String, CliError> {
    let installed = crate::runtime::discover_plugins_for_runtime(context)?;
    let plugin = unique_installed_plugin(&installed, id)?;
    validate_manifest_assets(plugin)?;
    let store = prepare_plugins_dir(context)?;
    if ensure_managed_plugin_path(&store, plugin).is_ok() {
        return Ok(t_with_params("cli.plugin.alreadyManaged", &[("id", id)]));
    }
    snapshot_marketplace_manifest(context, plugin)?;
    let target = store.join(validated_target_name(id)?);
    if target.exists() {
        return Err(plugin_load_error(
            id,
            t("cli.plugin.managedImportTargetExists"),
        ));
    }
    let staging = store.join(format!(".install-import-{}", Uuid::new_v4()));
    let result = (|| {
        let before = fingerprint_tree(&plugin.root_dir)?;
        copy_tree(&plugin.root_dir, &staging)?;
        if before != fingerprint_tree(&plugin.root_dir)? || before != fingerprint_tree(&staging)? {
            return Err(plugin_load_error(
                id,
                t("cli.plugin.sourceChangedDuringImport"),
            ));
        }
        // Indexed market-only packages use their pinned declaration; verify all
        // relative assets against the actual copied tree before committing it.
        let mut staged = plugin.clone();
        staged.root_dir = staging.clone();
        validate_manifest_assets(&staged)?;
        write_install_receipt(&staging, plugin, &before, None, None)?;
        let recovery = recovery_path(&store, id, "import-original")?;
        let journal = transaction::Journal::mutation(
            context, &store, id, &target, &recovery, &staging, false,
        )?;
        transaction::checkpoint("import-prepared");
        fs::rename(&staging, &target)
            .map_err(|e| file_error(&target, &t("cli.plugin.commitManagedImport"), e))?;
        transaction::checkpoint("import-files");
        let mut committed = plugin.clone();
        committed.root_dir = target.clone();
        if let Err(error) = validate_manifest_assets(&committed) {
            fs::rename(&target, &staging)
                .map_err(|e| file_error(&target, &t("cli.plugin.rollbackInvalidImport"), e))?;
            return Err(error);
        }
        if let Err(error) = write_managed_index(
            &store,
            &context.workspace_root,
            id,
            Some((&target, &plugin.manifest.version)),
            true,
            &target,
            &journal,
        ) {
            fs::rename(&target, &staging)
                .map_err(|e| file_error(&target, &t("cli.plugin.rollbackManagedImport"), e))?;
            return Err(error);
        }
        transaction::checkpoint("import-index");
        journal.commit()?;
        invalidate_plugin_runtime(context)?;
        Ok(format!(
            "plugin: imported\nid={id}\npath={}\nsource_preserved=true",
            target.display()
        ))
    })();
    cleanup_staging(&staging);
    result
}

fn write_managed_index(
    store: &Path,
    workspace: &Path,
    id: &str,
    package: Option<(&Path, &str)>,
    local_import: bool,
    installation_path: &Path,
    journal: &transaction::Journal,
) -> Result<(), CliError> {
    let captured = index_revision::capture(store).map_err(|e| plugin_load_error(id, e))?;
    let mut value: Value = captured
        .bytes
        .as_ref()
        .map(|bytes| serde_json::from_slice(bytes))
        .transpose()
        .map_err(|e| plugin_load_error(id, e.to_string()))?
        .unwrap_or_else(|| serde_json::json!({}));
    let root = value
        .as_object_mut()
        .ok_or_else(|| plugin_load_error(id, t("cli.plugin.indexNotObject")))?;
    let plugins = root
        .entry("plugins")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| plugin_load_error(id, t("cli.plugin.indexPluginsNotObject")))?;
    let normalize = |path: &Path| {
        path.canonicalize().unwrap_or_else(|_| {
            path.parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(path.file_name())
                .map(|(parent, file)| parent.join(file))
                .unwrap_or_else(|| path.to_path_buf())
        })
    };
    let target = normalize(installation_path);
    let mut entries = plugins
        .get(id)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matches_target = |entry: &Value| {
        entry
            .get("installPath")
            .and_then(Value::as_str)
            .is_some_and(|path| {
                let path = Path::new(path);
                let path = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    store.join(path)
                };
                normalize(&path) == target
            })
    };
    let previous = entries.iter().find(|entry| matches_target(entry)).cloned();
    entries.retain(|entry| !matches_target(entry));
    if let Some((path, version)) = package {
        let mut record = if local_import {
            serde_json::json!({"scope":"local","projectPath":workspace})
        } else {
            previous.unwrap_or_else(|| serde_json::json!({"scope":"user"}))
        };
        record["version"] = version.into();
        record["installPath"] = path.display().to_string().into();
        entries.push(record);
    }
    if entries.is_empty() {
        plugins.remove(id);
    } else {
        plugins.insert(id.into(), Value::Array(entries));
    }
    root.insert("version".into(), 2.into());
    let bytes =
        serde_json::to_vec_pretty(&value).map_err(|e| plugin_load_error(id, e.to_string()))?;
    journal.write_index(store, &bytes)
}

fn update_plugin_with_source(
    context: &mut CliContext,
    plugin_id: &str,
    source: &Path,
    origin: Option<poem_plugins::install_receipt::Source>,
    verified: Option<&VerifiedMarketplaceCommit<'_>>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    require_plugin_write(context)?;
    if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(poem_plugins::pvix::PVIX_EXTENSION))
    {
        let temp = tempfile::tempdir()
            .map_err(|error| file_error(source, &t("cli.plugin.createPvixDir"), error))?;
        let checked_archive = poem_plugins::source_policy::checked_archive_copy(source)
            .map_err(|reason| plugin_load_error("<source-policy>", reason))?;
        poem_plugins::pvix::extract_archive(checked_archive.path(), temp.path())
            .map_err(|error| plugin_load_error(plugin_id, error.to_string()))?;
        let origin = poem_plugins::install_receipt::Source::LocalArchive {
            archive_sha256: archive_digest(checked_archive.path())?,
        };
        return update_plugin_with_source(
            context,
            plugin_id,
            temp.path(),
            Some(origin),
            verified,
            check,
        );
    }
    let plugin_id = plugin_id.trim();
    if plugin_id.is_empty() {
        return Err(CliError::InvalidInput {
            reason: t("cli.plugin.idEmpty"),
        });
    }
    let installed = crate::runtime::discover_plugins_for_runtime(context)?;
    let current = unique_installed_plugin(&installed, plugin_id)?;
    let source_plugin = load_plugin_source(source)?;
    if source_plugin.manifest.id != plugin_id
        && source_plugin.manifest.id != parse_plugin_identifier(plugin_id).name
    {
        return Err(plugin_load_error(
            plugin_id,
            t_with_params(
                "cli.plugin.sourceIdMismatch",
                &[("id", source_plugin.manifest.id.to_string().as_str())],
            ),
        ));
    }
    match compare_versions(&source_plugin.manifest.version, &current.manifest.version) {
        std::cmp::Ordering::Less => {
            return Err(plugin_load_error(
                plugin_id,
                t_with_params(
                    "cli.plugin.wouldDowngrade",
                    &[
                        ("current", current.manifest.version.to_string().as_str()),
                        (
                            "source",
                            source_plugin.manifest.version.to_string().as_str(),
                        ),
                    ],
                ),
            ));
        }
        std::cmp::Ordering::Equal => {
            let source_fingerprint = fingerprint_tree(&source_plugin.root_dir)?;
            let current_fingerprint = fingerprint_tree(&current.root_dir)?;
            if source_fingerprint == current_fingerprint
                && poem_plugins::install_receipt::verify(
                    &current.root_dir,
                    &current.manifest.id,
                    &current.manifest.version,
                    &current_fingerprint,
                )
                .ok()
                .flatten()
                .is_some_and(|receipt| {
                    origin.as_ref().map_or_else(
                        || {
                            poem_plugins::install_receipt::Source::directory(
                                &source_plugin.root_dir,
                            )
                            .is_ok_and(|source| source == receipt.source)
                        },
                        |source| source == &receipt.source,
                    )
                })
            {
                return Ok(format!(
                    "plugin: up-to-date\nid={plugin_id}\nversion={}\npath={}",
                    current.manifest.version,
                    current.root_dir.display()
                ));
            }
        }
        std::cmp::Ordering::Greater => {}
    }
    validate_dependencies(&source_plugin.manifest, &installed, Some(plugin_id))?;

    let plugins_dir = prepare_plugins_dir(context)?;
    ensure_managed_plugin_path(&plugins_dir, current)?;
    let (staging, fingerprint) = stage_plugin_copy(&source_plugin, &plugins_dir)?;
    let mut receipt_plugin = source_plugin.clone();
    receipt_plugin.manifest.id = current.manifest.id.clone();
    write_install_receipt(&staging, &receipt_plugin, &fingerprint, origin, verified)?;
    let recovery = recovery_path(
        &plugins_dir,
        plugin_id,
        &format!("v{}", current.manifest.version),
    )?;
    let journal =
        transaction::Journal::begin(&plugins_dir, &current.root_dir, &recovery, &staging)?;
    transaction::checkpoint("prepared");
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    let previous_hosts = retire_plugin_hosts(context, plugin_id)?;
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    if let Err(error) = fs::rename(&current.root_dir, &recovery) {
        cleanup_staging(&staging);
        let runtime = restore_plugin_hosts(context, &previous_hosts);
        return Err(plugin_load_error(
            plugin_id,
            t_with_params(
                "cli.plugin.preserveBeforeUpdate",
                &[
                    ("error", error.to_string().as_str()),
                    ("runtime", runtime.to_string().as_str()),
                ],
            ),
        ));
    }
    transaction::checkpoint("old-moved");
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    if let Err(error) = fs::rename(&staging, &current.root_dir) {
        let rollback = fs::rename(&recovery, &current.root_dir);
        cleanup_staging(&staging);
        return Err(plugin_load_error(
            plugin_id,
            match rollback {
                Ok(()) => t_with_params(
                    "cli.plugin.updateRestored",
                    &[
                        ("error", error.to_string().as_str()),
                        (
                            "runtime",
                            restore_plugin_hosts(context, &previous_hosts).as_str(),
                        ),
                    ],
                ),
                Err(rollback_error) => t_with_params(
                    "cli.plugin.updateRollbackFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        ("rollback_error", rollback_error.to_string().as_str()),
                    ],
                ),
            },
        ));
    }
    transaction::checkpoint("new-moved");
    if let Err(error) = verify_committed_plugin(&current.root_dir, &source_plugin.manifest) {
        let failed = recovery_path(&plugins_dir, plugin_id, "failed-update")?;
        let moved_failed = fs::rename(&current.root_dir, &failed);
        let restored = fs::rename(&recovery, &current.root_dir);
        let runtime = if restored.is_ok() {
            restore_plugin_hosts(context, &previous_hosts)
        } else {
            t("cli.plugin.runtimeNotRestored")
        };
        return Err(plugin_load_error(
            plugin_id,
            t_with_params(
                "cli.plugin.postCommitVerifyFailed",
                &[
                    ("error", error.to_string().as_str()),
                    ("preserved", moved_failed.is_ok().to_string().as_str()),
                    ("restored", restored.is_ok().to_string().as_str()),
                    ("runtime", runtime.as_str()),
                ],
            ),
        ));
    }
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    if plugins_dir.join("installed_plugins.json").is_file() {
        if let Err(error) = write_managed_index(
            &plugins_dir,
            &context.workspace_root,
            plugin_id,
            Some((&current.root_dir, &source_plugin.manifest.version)),
            false,
            &current.root_dir,
            &journal,
        ) {
            let failed = recovery_path(&plugins_dir, plugin_id, "index-failed")?;
            fs::rename(&current.root_dir, &failed).map_err(|e| {
                file_error(&current.root_dir, &t("cli.plugin.preserveFailedUpdate"), e)
            })?;
            fs::rename(&recovery, &current.root_dir).map_err(|e| {
                file_error(
                    &current.root_dir,
                    &t("cli.plugin.restoreUpdateAfterIndexFailure"),
                    e,
                )
            })?;
            return Err(plugin_load_error(
                plugin_id,
                t_with_params(
                    "cli.plugin.indexUpdateFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        (
                            "runtime",
                            restore_plugin_hosts(context, &previous_hosts).as_str(),
                        ),
                    ],
                ),
            ));
        }
    }
    transaction::checkpoint("index-written");
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    journal.commit()?;
    invalidate_plugin_runtime(context)?;
    Ok(format!(
        "plugin: updated\nid={plugin_id}\nfrom_version={}\nto_version={}\npath={}\nsha256={}\nrecovery_path={}\napply_boundary=next_query",
        current.manifest.version,
        source_plugin.manifest.version,
        current.root_dir.display(),
        fingerprint,
        recovery.display()
    ))
}

fn remove_plugin(
    context: &mut CliContext,
    plugin_id: &str,
    data: poem_plugins::plugin_settings::DataDisposition,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    require_plugin_write(context)?;
    let plugin_id = plugin_id.trim();
    let installed = crate::runtime::discover_plugins_for_runtime(context)?;
    let current = unique_installed_plugin(&installed, plugin_id)?;
    let dependents = installed
        .iter()
        .filter(|candidate| candidate.manifest.id != plugin_id)
        .filter(|candidate| manifest_depends_on(&candidate.manifest, plugin_id))
        .map(|candidate| candidate.manifest.id.clone())
        .collect::<Vec<_>>();
    if !dependents.is_empty() {
        return Err(plugin_load_error(
            plugin_id,
            t_with_params(
                "cli.plugin.removeRequiredBy",
                &[("dependents", dependents.join(", ").as_str())],
            ),
        ));
    }

    let plugins_dir = prepare_plugins_dir(context)?;
    ensure_managed_plugin_path(&plugins_dir, current)?;
    let was_enabled = context
        .runtime_config
        .project
        .enabled_plugins
        .iter()
        .any(|id| id == plugin_id);
    let recovery = recovery_path(&plugins_dir, plugin_id, "removed")?;
    let placeholder = plugins_dir.join(format!(".install-remove-{}", Uuid::new_v4()));
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    let journal = transaction::Journal::mutation(
        context,
        &plugins_dir,
        plugin_id,
        &current.root_dir,
        &recovery,
        &placeholder,
        true,
    )?;
    transaction::checkpoint("remove-prepared");
    if was_enabled {
        journal.write_enabled_checked(context, false, check)?;
    }
    transaction::checkpoint("remove-config");
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    let previous_hosts = retire_plugin_hosts(context, plugin_id)?;
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    if let Err(error) = fs::rename(&current.root_dir, &recovery) {
        let restore_config = if was_enabled {
            journal.write_enabled(context, true).err()
        } else {
            None
        };
        return Err(plugin_load_error(
            plugin_id,
            match restore_config {
                None => t_with_params(
                    "cli.plugin.recoveryMoveFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        (
                            "runtime",
                            restore_plugin_hosts(context, &previous_hosts).as_str(),
                        ),
                    ],
                ),
                Some(config_error) => t_with_params(
                    "cli.plugin.recoveryMoveRestoreFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        ("config_error", config_error.to_string().as_str()),
                    ],
                ),
            },
        ));
    }
    transaction::checkpoint("remove-files");
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    if plugins_dir.join("installed_plugins.json").is_file() {
        if let Err(error) = write_managed_index(
            &plugins_dir,
            &context.workspace_root,
            plugin_id,
            None,
            false,
            &current.root_dir,
            &journal,
        ) {
            fs::rename(&recovery, &current.root_dir).map_err(|e| {
                file_error(
                    &current.root_dir,
                    &t("cli.plugin.restoreRemovalAfterIndexFailure"),
                    e,
                )
            })?;
            if was_enabled {
                journal.write_enabled(context, true)?;
            }
            return Err(plugin_load_error(
                plugin_id,
                t_with_params(
                    "cli.plugin.indexRemovalFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        (
                            "runtime",
                            restore_plugin_hosts(context, &previous_hosts).as_str(),
                        ),
                    ],
                ),
            ));
        }
    }
    transaction::checkpoint("remove-index");
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    journal.commit()?;
    invalidate_plugin_runtime(context)?;
    // Only after the removal committed: a failed or rolled-back removal must never delete data.
    let data_line = match poem_plugins::plugin_settings::apply_disposition(plugin_id, data) {
        Ok(report) => match report.disposition {
            poem_plugins::plugin_settings::DataDisposition::Keep if report.had_data => {
                "\nplugin_data=kept\nplugin_data_note=a reinstall of this plugin finds it again"
                    .to_string()
            }
            poem_plugins::plugin_settings::DataDisposition::Keep => {
                "\nplugin_data=none".to_string()
            }
            poem_plugins::plugin_settings::DataDisposition::Purge if report.had_data => {
                format!(
                    "\nplugin_data=purged\nplugin_data_bytes_removed={}",
                    report.bytes_removed
                )
            }
            poem_plugins::plugin_settings::DataDisposition::Purge => {
                "\nplugin_data=none".to_string()
            }
        },
        // The plugin itself is already removed; report the data problem instead of failing.
        Err(error) => format!("\nplugin_data=purge_failed\nplugin_data_error={error}"),
    };
    Ok(format!(
        "plugin: removed\nid={plugin_id}\nstatus=disabled\nrecoverable=true\nrecovery_path={}\napply_boundary=next_query{data_line}",
        recovery.display()
    ))
}

fn require_plugin_write(context: &CliContext) -> Result<(), CliError> {
    if context.allow_write {
        Ok(())
    } else {
        Err(CliError::PermissionDenied)
    }
}

fn retire_plugin_hosts(context: &CliContext, id: &str) -> Result<Vec<String>, CliError> {
    let mut controller = context
        .mcp_runtime
        .lock()
        .map_err(|_| plugin_load_error(id, t("cli.plugin.mcpLockPoisoned")))?;
    let prefix = format!("plugin:{id}:");
    let hosts = controller
        .active_provider_leases()
        .into_keys()
        .filter(|name| name.starts_with(&prefix))
        .collect();
    controller.retire_plugin(id);
    Ok(hosts)
}

fn restore_plugin_hosts(context: &CliContext, hosts: &[String]) -> String {
    let mut controller = match context.mcp_runtime.lock() {
        Ok(controller) => controller,
        Err(_) => return t("cli.plugin.runtimeRestoreLockPoisoned"),
    };
    controller.sync_without_startup(context);
    let errors = hosts
        .iter()
        .filter_map(|host| {
            controller
                .connect(context, host)
                .err()
                .map(|error| format!("{host}: {error}"))
        })
        .collect::<Vec<_>>();
    if errors.is_empty() {
        t("cli.plugin.previousRuntimeRestored")
    } else {
        t_with_params(
            "cli.plugin.runtimeRestoreFailed",
            &[("errors", errors.join("; ").as_str())],
        )
    }
}

fn package_plugin(source: &Path, output: Option<&Path>) -> Result<String, CliError> {
    let plugin = load_plugin_source(source)?;
    let manifest = poem_plugins::pvix::PvixManifest::from_plugin_manifest(&plugin.manifest);
    let output = output
        .map(PathBuf::from)
        .unwrap_or_else(|| source.with_extension("pvix"));
    let inspection = poem_plugins::pvix::pack_directory(source, &output, &manifest)
        .map_err(|error| plugin_load_error(&manifest.id, error.to_string()))?;
    Ok(format!(
        "plugin: packaged\nid={}\nversion={}\npath={}\nsha256={}",
        manifest.id,
        manifest.version,
        output.display(),
        inspection.sha256
    ))
}

fn package_mcp_plugin(
    id: &str,
    version: &str,
    source: &Path,
    output: Option<&Path>,
) -> Result<String, CliError> {
    let mut manifest = poem_plugins::pvix::PvixManifest::new(id, version);
    manifest.display_name = id.replace('-', " ");
    manifest.runtime = "mcp".to_string();
    if source.join("mcp.json").is_file() {
        manifest.mcp_config = Some("mcp.json".to_string());
    }
    let output = output
        .map(PathBuf::from)
        .unwrap_or_else(|| source.with_extension("pvix"));
    let inspection = poem_plugins::pvix::pack_directory(source, &output, &manifest)
        .map_err(|error| plugin_load_error(id, error.to_string()))?;
    Ok(format!(
        "plugin: packaged\nid={}\nversion={}\npath={}\nsha256={}",
        id,
        version,
        output.display(),
        inspection.sha256
    ))
}

fn load_plugin_source(source: &Path) -> Result<DiscoveredPlugin, CliError> {
    let canonical = fs::canonicalize(source)
        .map_err(|error| file_error(source, &t("cli.plugin.resolveSource"), error))?;
    let plugin = PluginDiscovery::discover_plugin_dir(&canonical).map_err(|error| {
        plugin_load_error(
            "<source>",
            t_with_params(
                "cli.plugin.sourceLoadFailed",
                &[("error", error.to_string().as_str())],
            ),
        )
    })?;
    validate_manifest_assets(&plugin)?;
    Ok(plugin)
}

fn validate_manifest_assets(plugin: &DiscoveredPlugin) -> Result<(), CliError> {
    plugin
        .manifest
        .validate_host_compatibility(plugin_host_version())
        .map_err(|e| plugin_load_error(&plugin.manifest.id, e.to_string()))?;
    poem_plugins::service::validate_package_assets(plugin)
        .map_err(|error| plugin_load_error(&plugin.manifest.id, error.to_string()))?;
    validated_target_name(&plugin.manifest.id)?;
    let manifest = &plugin.manifest;
    let mut paths = Vec::<(&str, &str)>::new();
    if manifest_explicitly_declares_entry(plugin)? || !manifest.tools.is_empty() {
        paths.push(("entry", &manifest.entry));
    }
    paths.extend(
        manifest
            .commands
            .paths
            .iter()
            .map(|path| ("command", path.as_str())),
    );
    paths.extend(
        manifest
            .commands
            .metadata
            .values()
            .filter_map(|command| command.source.as_deref())
            .map(|path| ("command source", path)),
    );
    paths.extend(manifest.agents.iter().map(|path| ("agent", path.as_str())));
    paths.extend(manifest.skills.iter().map(|path| ("skill", path.as_str())));
    paths.extend(
        manifest
            .output_styles
            .iter()
            .map(|path| ("output style", path.as_str())),
    );
    for (label, path) in paths {
        validate_declared_path(&plugin.root_dir, label, path, true)?;
    }
    for (label, value) in [
        ("hooks", manifest.hooks.as_ref()),
        ("MCP servers", manifest.mcp_servers.as_ref()),
        ("LSP servers", manifest.lsp_servers.as_ref()),
    ] {
        if let Some(path) = value.and_then(Value::as_str) {
            validate_declared_path(&plugin.root_dir, label, path, true)?;
        }
    }
    Ok(())
}

fn manifest_explicitly_declares_entry(plugin: &DiscoveredPlugin) -> Result<bool, CliError> {
    match plugin.config_format {
        poem_plugins::ConfigFormat::Skill => Ok(false),
        poem_plugins::ConfigFormat::Toml => Ok(true),
        poem_plugins::ConfigFormat::Json => {
            let source = poem_plugins::manifest::read_manifest_text(&plugin.config_path)
                .map_err(|error| plugin_load_error(&plugin.manifest.id, error.to_string()))?;
            let value: Value = serde_json::from_str(&source).map_err(|error| {
                plugin_load_error(
                    &plugin.manifest.id,
                    t_with_params(
                        "cli.plugin.manifestInvalid",
                        &[("error", error.to_string().as_str())],
                    ),
                )
            })?;
            Ok(value.get("entry").is_some()
                || value
                    .pointer("/extensions/com.poem/runtime/entry")
                    .is_some())
        }
    }
}

fn validate_declared_path(
    root: &Path,
    label: &str,
    declared: &str,
    must_exist: bool,
) -> Result<PathBuf, CliError> {
    let trimmed = declared
        .trim()
        .trim_start_matches("./")
        .trim_start_matches(".\\");
    let path = Path::new(trimmed);
    if trimmed.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(plugin_load_error(
            "<manifest>",
            t_with_params(
                "cli.plugin.pathOutsideDir",
                &[
                    ("label", label),
                    ("declared", declared.to_string().as_str()),
                ],
            ),
        ));
    }
    let resolved = root.join(path);
    if must_exist && !resolved.exists() {
        return Err(plugin_load_error(
            "<manifest>",
            t_with_params(
                "cli.plugin.pathMissing",
                &[
                    ("label", label),
                    ("path", resolved.display().to_string().as_str()),
                ],
            ),
        ));
    }
    Ok(resolved)
}

fn validated_target_name(plugin_id: &str) -> Result<&str, CliError> {
    let trimmed = plugin_id.trim();
    let safe_chars = trimmed.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '@')
    });
    let one_component = matches!(
        Path::new(trimmed)
            .components()
            .collect::<Vec<_>>()
            .as_slice(),
        [Component::Normal(_)]
    );
    let windows_reserved = matches!(
        trimmed
            .trim_end_matches(['.', ' '])
            .to_ascii_uppercase()
            .as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if trimmed.is_empty()
        || !safe_chars
        || !one_component
        || windows_reserved
        || trimmed.ends_with(['.', ' '])
    {
        return Err(plugin_load_error(
            plugin_id,
            t("cli.plugin.unsafeInstallDir"),
        ));
    }
    Ok(trimmed)
}

fn validate_dependencies(
    manifest: &PluginManifest,
    installed: &[DiscoveredPlugin],
    replacing: Option<&str>,
) -> Result<(), CliError> {
    let before: Vec<_> = installed.iter().map(|p| &p.manifest).collect();
    let mut proposed: Vec<_> = installed
        .iter()
        .filter(|p| replacing != Some(p.manifest.id.as_str()))
        .map(|p| &p.manifest)
        .collect();
    proposed.push(manifest);
    let graph = poem_plugins::dependency_graph::resolve(&proposed, None, plugin_host_version());
    if let Some(error) = graph.blocked.get(&manifest.id) {
        return Err(plugin_load_error(&manifest.id, error.clone()));
    }
    let previous = poem_plugins::dependency_graph::resolve(&before, None, plugin_host_version());
    for (id, error) in graph.blocked {
        if !previous.blocked.contains_key(&id) {
            return Err(plugin_load_error(
                &manifest.id,
                t_with_params(
                    "cli.plugin.wouldInvalidate",
                    &[
                        ("id", id.to_string().as_str()),
                        ("error", error.to_string().as_str()),
                    ],
                ),
            ));
        }
    }
    Ok(())
}

fn manifest_depends_on(manifest: &PluginManifest, plugin_id: &str) -> bool {
    if manifest
        .dependencies
        .keys()
        .any(|dependency| poem_plugins::dependency_graph::matches_id(plugin_id, dependency))
    {
        return true;
    }
    let target = parse_plugin_identifier(plugin_id);
    manifest.dependency_refs.iter().any(|dependency| {
        if dependency == plugin_id {
            return true;
        }
        let parsed = parse_plugin_identifier(dependency);
        parsed.marketplace.is_none() && parsed.name == target.name
    })
}

fn prepare_plugins_dir(context: &CliContext) -> Result<PathBuf, CliError> {
    let path = crate::runtime::plugin_directory_for_runtime(context);
    fs::create_dir_all(&path)
        .map_err(|error| file_error(&path, &t("cli.plugin.createDir"), error))?;
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| file_error(&path, &t("cli.plugin.inspectDir"), error))?;
    if metadata.file_type().is_symlink() {
        return Err(plugin_load_error(
            "<store>",
            t_with_params(
                "cli.plugin.dirSymlink",
                &[("path", path.display().to_string().as_str())],
            ),
        ));
    }
    fs::canonicalize(&path).map_err(|error| file_error(&path, &t("cli.plugin.resolveDir"), error))
}

fn stage_plugin_copy(
    source: &DiscoveredPlugin,
    plugins_dir: &Path,
) -> Result<(PathBuf, String), CliError> {
    let canonical_source = fs::canonicalize(&source.root_dir)
        .map_err(|error| file_error(&source.root_dir, &t("cli.plugin.resolveSource"), error))?;
    if canonical_source == plugins_dir || canonical_source.starts_with(plugins_dir) {
        return Err(plugin_load_error(
            &source.manifest.id,
            t("cli.plugin.sourceOutsideActiveDir"),
        ));
    }
    let staging = plugins_dir.join(format!(
        ".install-{}-{}",
        validated_target_name(&source.manifest.id)?,
        Uuid::new_v4()
    ));
    let result = (|| {
        let before = fingerprint_tree(&canonical_source)?;
        copy_tree(&canonical_source, &staging)?;
        let after = fingerprint_tree(&canonical_source)?;
        let copied = fingerprint_tree(&staging)?;
        if before != after || before != copied {
            return Err(plugin_load_error(
                &source.manifest.id,
                t("cli.plugin.copySourceChanged"),
            ));
        }
        let mut staged = PluginDiscovery::discover_plugin_dir(&staging).map_err(|error| {
            plugin_load_error(
                &source.manifest.id,
                t_with_params(
                    "cli.plugin.copiedManifestInvalid",
                    &[("error", error.to_string().as_str())],
                ),
            )
        })?;
        // A standalone skill's identity comes from its final directory, never
        // from the random staging directory. Content was verified above.
        if staged.config_format == poem_plugins::ConfigFormat::Skill {
            staged.manifest.id = source.manifest.id.clone();
        }
        if staged.manifest.id != source.manifest.id
            || staged.manifest.version != source.manifest.version
        {
            return Err(plugin_load_error(
                &source.manifest.id,
                t("cli.plugin.copiedIdentityMismatch"),
            ));
        }
        validate_manifest_assets(&staged)?;
        Ok(before)
    })();
    match result {
        Ok(fingerprint) => Ok((staging, fingerprint)),
        Err(error) => {
            cleanup_staging(&staging);
            Err(error)
        }
    }
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), CliError> {
    fs::create_dir(destination)
        .map_err(|error| file_error(destination, &t("cli.plugin.createStagingDir"), error))?;
    copy_directory_contents(source, destination, source)
}

fn copy_directory_contents(source: &Path, destination: &Path, root: &Path) -> Result<(), CliError> {
    let mut entries = fs::read_dir(source)
        .map_err(|error| file_error(source, &t("cli.plugin.readSourceDir"), error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| file_error(source, &t("cli.plugin.readSourceEntry"), error))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if source == root && entry.file_name() == poem_plugins::install_receipt::FILE_NAME {
            continue;
        }
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path)
            .map_err(|error| file_error(&source_path, &t("cli.plugin.inspectSource"), error))?;
        if metadata.file_type().is_symlink() {
            return Err(plugin_load_error(
                "<source>",
                t_with_params(
                    "cli.plugin.symlinkNotAllowed",
                    &[("path", source_path.display().to_string().as_str())],
                ),
            ));
        }
        if metadata.is_dir() {
            fs::create_dir(&destination_path).map_err(|error| {
                file_error(&destination_path, &t("cli.plugin.createSubdir"), error)
            })?;
            copy_directory_contents(&source_path, &destination_path, root)?;
            fs::set_permissions(&destination_path, metadata.permissions()).map_err(|error| {
                file_error(
                    &destination_path,
                    &t("cli.plugin.preserveDirPermissions"),
                    error,
                )
            })?;
        } else if metadata.is_file() {
            copy_file(&source_path, &destination_path, &metadata)?;
        } else {
            return Err(plugin_load_error(
                "<source>",
                t_with_params(
                    "cli.plugin.unsupportedEntry",
                    &[("path", source_path.display().to_string().as_str())],
                ),
            ));
        }
    }
    Ok(())
}

fn copy_file(source: &Path, destination: &Path, metadata: &fs::Metadata) -> Result<(), CliError> {
    let mut reader = File::open(source)
        .map_err(|error| file_error(source, &t("cli.plugin.openSourceFile"), error))?;
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| file_error(destination, &t("cli.plugin.createFile"), error))?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| file_error(source, &t("cli.plugin.readSourceFile"), error))?;
        if read == 0 {
            break;
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|error| file_error(destination, &t("cli.plugin.writeFile"), error))?;
    }
    writer
        .sync_all()
        .map_err(|error| file_error(destination, &t("cli.plugin.flushFile"), error))?;
    fs::set_permissions(destination, metadata.permissions())
        .map_err(|error| file_error(destination, &t("cli.plugin.preserveFilePermissions"), error))
}

/// Content fingerprint of a plugin directory.
///
/// Hashing every byte takes ~0.6 s for a package that bundles a native driver, and the GUI asks
/// for it on every catalog refresh and host call, from the main thread. The result is therefore
/// cached per directory, keyed by a cheap stat-only signature (relative path, size, modified
/// time of every entry). Any change to a file, or any added or removed file, changes the
/// signature and forces a real re-hash, so the fingerprint still tracks content changes. Two
/// edits that keep both size and modified time identical would be missed, which is why a
/// signature is also never trusted when a file's modified time is within the last two seconds
/// (the filesystem's timestamp granularity window).
pub fn plugin_content_fingerprint(root: &Path) -> Result<String, CliError> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, (String, String)>>,
    > = std::sync::OnceLock::new();
    let signature = match stat_signature(root) {
        Ok(signature) => Some(signature),
        Err(_) => None,
    };
    let cache = CACHE.get_or_init(Default::default);
    if let Some(signature) = &signature {
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_signature, fingerprint)) = guard.get(root)
            && cached_signature == &signature.0
        {
            return Ok(fingerprint.clone());
        }
    }
    let fingerprint = fingerprint_tree(root)?;
    if let Some((text, recent)) = signature
        && !recent
    {
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.len() >= 64 {
            guard.clear();
        }
        guard.insert(root.to_path_buf(), (text, fingerprint.clone()));
    }
    Ok(fingerprint)
}

/// Stat-only description of a directory tree, plus whether any entry changed in the last two
/// seconds (such a signature is not cached). Symlinks and unreadable entries are an error, so the
/// caller falls back to the full hash, which reports them properly.
fn stat_signature(root: &Path) -> Result<(String, bool), std::io::Error> {
    fn walk(
        root: &Path,
        dir: &Path,
        out: &mut String,
        recent: &mut bool,
        count: &mut usize,
    ) -> Result<(), std::io::Error> {
        let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                return Err(std::io::Error::other("symlink"));
            }
            *count += 1;
            if *count > 20_000 {
                return Err(std::io::Error::other("too many entries"));
            }
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let modified = metadata.modified()?;
            if modified
                .elapsed()
                .map_or(true, |age| age < std::time::Duration::from_secs(2))
            {
                *recent = true;
            }
            let nanos = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            out.push_str(&format!(
                "{relative}|{}|{}|{nanos}\n",
                metadata.is_dir() as u8,
                metadata.len()
            ));
            if metadata.is_dir() {
                walk(root, &path, out, recent, count)?;
            }
        }
        Ok(())
    }
    let mut text = String::new();
    let mut recent = false;
    let mut count = 0;
    walk(root, root, &mut text, &mut recent, &mut count)?;
    Ok((text, recent))
}

fn fingerprint_tree(root: &Path) -> Result<String, CliError> {
    let mut files = 0_usize;
    let mut bytes = 0_u64;
    let mut digest = Sha256::new();
    fingerprint_directory(root, root, &mut files, &mut bytes, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn fingerprint_directory(
    root: &Path,
    directory: &Path,
    files: &mut usize,
    bytes: &mut u64,
    digest: &mut Sha256,
) -> Result<(), CliError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| file_error(directory, &t("cli.plugin.readDir"), error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| file_error(directory, &t("cli.plugin.readEntry"), error))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| file_error(&path, &t("cli.plugin.inspectEntry"), error))?;
        if metadata.file_type().is_symlink() {
            return Err(plugin_load_error(
                "<source>",
                t_with_params(
                    "cli.plugin.symlinkNotAllowed",
                    &[("path", path.display().to_string().as_str())],
                ),
            ));
        }
        if directory == root && entry.file_name() == poem_plugins::install_receipt::FILE_NAME {
            continue;
        }
        let relative = path.strip_prefix(root).map_err(|error| {
            plugin_load_error(
                "<source>",
                t_with_params(
                    "cli.plugin.normalizePathFailed",
                    &[("error", error.to_string().as_str())],
                ),
            )
        })?;
        let relative = relative.to_string_lossy().replace('\\', "/");
        if metadata.is_dir() {
            digest.update(b"D\0");
            digest.update(relative.as_bytes());
            fingerprint_directory(root, &path, files, bytes, digest)?;
        } else if metadata.is_file() {
            *files += 1;
            *bytes = bytes.saturating_add(metadata.len());
            if *bytes > MAX_PLUGIN_BYTES {
                return Err(plugin_load_error(
                    "<source>",
                    t_with_params(
                        "cli.plugin.exceedsLimits",
                        &[
                            ("maxFiles", MAX_PLUGIN_FILES.to_string().as_str()),
                            ("maxBytes", MAX_PLUGIN_BYTES.to_string().as_str()),
                        ],
                    ),
                ));
            }
            digest.update(b"F\0");
            digest.update(relative.as_bytes());
            digest.update(metadata.len().to_le_bytes());
            let mut file = File::open(&path)
                .map_err(|error| file_error(&path, &t("cli.plugin.hashFile"), error))?;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let read = file
                    .read(&mut buffer)
                    .map_err(|error| file_error(&path, &t("cli.plugin.hashFile"), error))?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
            }
        } else {
            return Err(plugin_load_error(
                "<source>",
                t_with_params(
                    "cli.plugin.unsupportedEntry",
                    &[("path", path.display().to_string().as_str())],
                ),
            ));
        }
    }
    Ok(())
}

fn ensure_unique_plugin_id(
    installed: &[DiscoveredPlugin],
    plugin_id: &str,
    allow_one: bool,
) -> Result<(), CliError> {
    let count = installed
        .iter()
        .filter(|plugin| plugin.manifest.id == plugin_id)
        .count();
    if count == 0 || (allow_one && count == 1) {
        Ok(())
    } else {
        Err(plugin_load_error(
            plugin_id,
            t_with_params(
                "cli.plugin.multipleInstallations",
                &[("count", count.to_string().as_str())],
            ),
        ))
    }
}

fn unique_installed_plugin<'a>(
    installed: &'a [DiscoveredPlugin],
    plugin_id: &str,
) -> Result<&'a DiscoveredPlugin, CliError> {
    if plugin_id.trim().is_empty() {
        return Err(CliError::InvalidInput {
            reason: t("cli.plugin.idEmpty"),
        });
    }
    let matches = installed
        .iter()
        .filter(|plugin| plugin.manifest.id == plugin_id)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [plugin] => Ok(*plugin),
        [] => Err(plugin_load_error(plugin_id, t("cli.plugin.notInstalled"))),
        _ => Err(plugin_load_error(
            plugin_id,
            t_with_params(
                "cli.plugin.ambiguousId",
                &[("count", matches.len().to_string().as_str())],
            ),
        )),
    }
}

fn ensure_managed_plugin_path(
    plugins_dir: &Path,
    plugin: &DiscoveredPlugin,
) -> Result<(), CliError> {
    let canonical = fs::canonicalize(&plugin.root_dir)
        .map_err(|error| file_error(&plugin.root_dir, &t("cli.plugin.resolveInstalled"), error))?;
    if canonical.parent() != Some(plugins_dir) {
        return Err(plugin_load_error(
            &plugin.manifest.id,
            t_with_params(
                "cli.plugin.installedOutsideDir",
                &[("path", canonical.display().to_string().as_str())],
            ),
        ));
    }
    Ok(())
}

fn verify_committed_plugin(path: &Path, expected: &PluginManifest) -> Result<(), CliError> {
    let committed = PluginDiscovery::discover_plugin_dir(path).map_err(|error| {
        plugin_load_error(
            &expected.id,
            t_with_params(
                "cli.plugin.reloadFailed",
                &[("error", error.to_string().as_str())],
            ),
        )
    })?;
    validate_manifest_assets(&committed)?;
    if committed.manifest.id != expected.id || committed.manifest.version != expected.version {
        return Err(plugin_load_error(
            &expected.id,
            t("cli.plugin.identityChangedAfterCommit"),
        ));
    }
    Ok(())
}

fn recovery_path(plugins_dir: &Path, plugin_id: &str, reason: &str) -> Result<PathBuf, CliError> {
    let recovery_dir = plugins_dir.join(".trash");
    fs::create_dir_all(&recovery_dir)
        .map_err(|error| file_error(&recovery_dir, &t("cli.plugin.createRecoveryDir"), error))?;
    Ok(recovery_dir.join(format!(
        "{}-{}-{}",
        validated_target_name(plugin_id)?,
        reason,
        Uuid::new_v4()
    )))
}

fn cleanup_staging(path: &Path) {
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(".install-"))
    {
        let _ = fs::remove_dir_all(path);
    }
}

fn plugin_load_error(plugin_name: &str, reason: String) -> CliError {
    CliError::PluginLoadError {
        plugin_name: plugin_name.to_string(),
        reason,
    }
}

fn file_error(path: &Path, operation: &str, error: std::io::Error) -> CliError {
    CliError::FileError {
        path: path.display().to_string(),
        reason: format!("{operation}: {error}"),
    }
}

fn set_plugin_enabled(
    context: &mut CliContext,
    plugin_id: &str,
    enabled: bool,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, CliError> {
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    require_plugin_write(context)?;
    let plugin_id = plugin_id.trim();
    if plugin_id.is_empty() {
        return Err(CliError::InvalidInput {
            reason: t("cli.plugin.idEmpty"),
        });
    }
    let discovered = crate::runtime::discover_plugins_for_runtime(context)?;
    if !discovered
        .iter()
        .any(|plugin| plugin.manifest.id == plugin_id)
    {
        return Err(CliError::InvalidInput {
            reason: t_with_params(
                "cli.plugin.notInstalledId",
                &[("id", plugin_id.to_string().as_str())],
            ),
        });
    }

    if enabled {
        crate::runtime::validate_plugin_activation(context, &discovered, plugin_id)?;
        if let Some(plugin) = discovered
            .iter()
            .find(|plugin| plugin.manifest.id == plugin_id)
        {
            validate_manifest_assets(plugin)?;
            snapshot_marketplace_manifest(context, plugin)?;
        }
    } else {
        crate::runtime::validate_plugin_deactivation(context, &discovered, plugin_id)?;
    }

    let store = prepare_plugins_dir(context)?;
    let target = &discovered
        .iter()
        .find(|plugin| plugin.manifest.id == plugin_id)
        .unwrap()
        .root_dir;
    // External packages have no package mutation; use a local placeholder for the journal.
    let target = if fs::canonicalize(target)
        .ok()
        .is_some_and(|p| p.parent() == Some(store.as_path()))
    {
        target.clone()
    } else {
        store.join(format!(".install-external-{}", Uuid::new_v4()))
    };
    let recovery = recovery_path(&store, plugin_id, "toggle")?;
    let staging = store.join(format!(".install-toggle-{}", Uuid::new_v4()));
    check().map_err(|error| plugin_load_error(plugin_id, error))?;
    let journal = transaction::Journal::mutation(
        context, &store, plugin_id, &target, &recovery, &staging, true,
    )?;
    transaction::checkpoint("toggle-prepared");
    let persisted = journal.write_enabled_checked(context, enabled, check)?;
    transaction::checkpoint("toggle-config");
    journal.commit()?;
    Ok(format!(
        "plugin: {}\nid={}\nstatus={}\napply_boundary=next_query\n{}",
        if enabled { "enabled" } else { "disabled" },
        plugin_id,
        if enabled { "active" } else { "disabled" },
        persisted
    ))
}

#[cfg(test)]
fn write_plugin_enabled(
    context: &mut CliContext,
    plugin_id: &str,
    enabled: bool,
) -> Result<String, CliError> {
    require_plugin_write(context)?;
    let path = crate::config::get_config_path_for_source(context, None)?;
    let mut guard = poem_config::commands::PluginSettingGuard::lock(&path, plugin_id)
        .map_err(|e| plugin_load_error(plugin_id, e.to_string()))?;
    let next = guard.prepare(Some(Value::Bool(enabled)));
    guard
        .publish_prepared(&next, || Ok(()))
        .map_err(|e| plugin_load_error(plugin_id, e.to_string()))?;
    drop(guard);
    finish_plugin_setting(context, &path)
}
fn finish_plugin_setting(context: &mut CliContext, path: &Path) -> Result<String, CliError> {
    poem_config::clear_global_cache();
    let persisted = format!("config_path={}\nsettings_source=auto", path.display());
    crate::settings_path::reload_context_after_settings_commit(context)?;
    invalidate_plugin_runtime(context)?;
    Ok(persisted)
}

/// Explicit best-effort migration, separate from read-only discovery.
pub fn migrate_enabled_plugin_snapshots(context: &CliContext) -> Vec<String> {
    if !context.allow_write {
        return vec![t("cli.plugin.migrationNeedsWrite")];
    }
    let report = match crate::runtime::plugin_discovery_report_for_runtime(context) {
        Ok(report) => report,
        Err(error) => return vec![error.to_string()],
    };
    let mut failures = report
        .diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.path.display(), diagnostic.message))
        .collect::<Vec<_>>();
    failures.extend(
        report
            .plugins
            .iter()
            .filter(|plugin| {
                context
                    .runtime_config
                    .project
                    .enabled_plugins
                    .contains(&plugin.manifest.id)
            })
            .filter_map(|plugin| {
                snapshot_marketplace_manifest(context, plugin)
                    .err()
                    .map(|error| format!("{}: {error}", plugin.manifest.id))
            }),
    );
    failures
}

/// Save the installed version's inline declaration in our store, never in an external cache.
pub(crate) fn snapshot_marketplace_manifest(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
) -> Result<(), CliError> {
    if plugin
        .config_path
        .file_name()
        .and_then(|name| name.to_str())
        != Some("marketplace.json")
    {
        return Ok(());
    }
    let catalog: Value =
        serde_json::from_str(&fs::read_to_string(&plugin.config_path).map_err(|e| {
            file_error(
                &plugin.config_path,
                &t("cli.plugin.readMarketplaceManifest"),
                e,
            )
        })?)
        .map_err(|e| plugin_load_error(&plugin.manifest.id, e.to_string()))?;
    let identity = parse_plugin_identifier(&plugin.manifest.id);
    let entry = catalog
        .get("plugins")
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries.iter().find(|entry| {
                entry.get("name").and_then(Value::as_str) == Some(identity.name.as_str())
            })
        });
    let Some(mut entry) = entry.cloned() else {
        return Err(plugin_load_error(
            &plugin.manifest.id,
            t("cli.plugin.declarationDisappeared"),
        ));
    };
    if entry
        .get("version")
        .and_then(Value::as_str)
        .is_some_and(|version| version != plugin.manifest.version)
    {
        return Err(plugin_load_error(
            &plugin.manifest.id,
            t("cli.plugin.versionChangedBeforeActivation"),
        ));
    }
    entry["version"] = plugin.manifest.version.clone().into();
    let directory = prepare_plugins_dir(context)?
        .join(".manifest-snapshots")
        .join(validated_target_name(&plugin.manifest.id)?);
    fs::create_dir_all(&directory)
        .map_err(|e| file_error(&directory, &t("cli.plugin.createSnapshotDir"), e))?;
    let path = directory.join(format!("{}.json", plugin.manifest.version));
    poem_config::commands::mutate_json_config_atomic(&path, |root| {
        *root = entry.as_object().unwrap().clone();
        Ok(())
    })
    .map_err(|e| plugin_load_error(&plugin.manifest.id, e.to_string()))
}

fn invalidate_plugin_runtime(context: &CliContext) -> Result<(), CliError> {
    *context
        .skill_listing_state
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.plugin.skillListingLockPoisoned"),
        })? = Default::default();
    *context
        .system_prompt_section_cache
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.plugin.systemPromptLockPoisoned"),
        })? = Default::default();
    Ok(())
}

/// 验证插件列表。
///
/// `plugins` 是插件名列表；返回值是验证结果。
pub fn validate_plugins(plugins: &[String]) -> Vec<String> {
    let mut errors = Vec::new();
    for plugin in plugins {
        if plugin.trim().is_empty() {
            errors.push(t("plugin.emptyPluginName"));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{ProjectConfig, ResolvedConfig};

    /// 每个测试根目录一份独立的用户级 settings。
    ///
    /// 进程级隔离只保证不碰真实 `~/.poem`；若多个测试共用同一个临时用户目录，前一个测试写入的
    /// `enabledPlugins` 会泄漏到后一个。路径只由 `root` 决定，所以重新拉起的子进程拿到同一份。
    fn isolated_runtime_config(
        root: &Path,
        project: ProjectConfig,
        loaded_files: Vec<PathBuf>,
    ) -> ResolvedConfig {
        let user_settings = root.join("user-home").join("settings.json");
        fs::create_dir_all(user_settings.parent().unwrap()).unwrap();
        if !user_settings.exists() {
            fs::write(&user_settings, "{}").unwrap();
        }
        ResolvedConfig::new_with_sources(
            project,
            loaded_files,
            vec![poem_config::ResolvedSettingsSource::new(
                poem_config::ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(user_settings),
            )],
        )
    }

    fn signed_marketplace_fixture(
        root: &Path,
    ) -> (
        Vec<u8>,
        poem_plugins::artifact_verification::VerifiedArtifact,
        PathBuf,
    ) {
        use base64::Engine as _;
        use ring::signature::KeyPair;
        let source = root.join("signed-source");
        write_plugin_source(
            &source,
            "signed-fixture",
            "1.0.0",
            &[],
            Some("authenticated payload"),
        );
        let plugin = load_plugin_source(&source).unwrap();
        let archive = root.join("signed.pvix");
        poem_plugins::pvix::pack_directory(
            &source,
            &archive,
            &poem_plugins::pvix::PvixManifest::from_plugin_manifest(&plugin.manifest),
        )
        .unwrap();
        let bytes = fs::read(archive).unwrap();
        let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
        let id = poem_plugins::install_receipt::digest(key.public_key().as_ref());
        let mut policy = poem_plugins::source_policy::Policy::default();
        policy.keys.insert(
            id.clone(),
            key.public_key()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );
        let path = root.join("source-policy.json");
        fs::write(&path, serde_json::to_vec(&policy).unwrap()).unwrap();
        let signature = base64::engine::general_purpose::STANDARD.encode(key.sign(&bytes).as_ref());
        let hash = poem_plugins::install_receipt::digest(&bytes);
        let proof = poem_plugins::artifact_verification::verify_marketplace_bytes(
            &bytes,
            &poem_plugins::artifact_verification::MarketplaceArtifact {
                plugin_id: "signed-fixture",
                plugin_version: "1.0.0",
                sha256: &hash,
                signature: &signature,
                signature_algorithm: "ed25519",
                signing_key_id: &id,
                source_url: "https://example.invalid/plugins",
            },
            &path,
        )
        .unwrap();
        (bytes, proof, path)
    }

    #[test]
    fn marketplace_native_entry_installs_exact_signed_archive_and_rejects_stale_policy() {
        let temp = tempfile::tempdir().unwrap();
        let (bytes, proof, policy_path) = signed_marketplace_fixture(temp.path());
        let store = temp.path().join("store");
        let mut context = plugin_management_context(temp.path(), &store);
        render_verified_marketplace_install(
            &mut context,
            &proof,
            &bytes,
            "https://example.invalid/plugins",
            &policy_path,
        )
        .unwrap();
        let installed = store.join("signed-fixture");
        assert_eq!(
            fs::read_to_string(installed.join("index.js")).unwrap(),
            "authenticated payload"
        );
        let receipt = poem_plugins::install_receipt::read(&installed)
            .unwrap()
            .unwrap();
        assert_eq!(
            receipt.content_sha256,
            plugin_content_fingerprint(&installed).unwrap()
        );
        assert!(
            matches!(receipt.source, poem_plugins::install_receipt::Source::VerifiedMarketplace { archive_sha256, key_fingerprint, .. }
            if archive_sha256 == proof.archive_sha256() && key_fingerprint == proof.key_fingerprint())
        );
        assert!(
            render_verified_marketplace_install(
                &mut context,
                &proof,
                b"different archive",
                "https://example.invalid/plugins",
                &policy_path
            )
            .is_err()
        );
        let mut policy = poem_plugins::source_policy::snapshot(&policy_path)
            .unwrap()
            .policy;
        policy.keys.clear();
        fs::write(&policy_path, serde_json::to_vec(&policy).unwrap()).unwrap();
        assert!(
            render_verified_marketplace_install(
                &mut context,
                &proof,
                &bytes,
                "https://example.invalid/plugins",
                &policy_path
            )
            .is_err()
        );
    }

    #[test]
    fn marketplace_receipt_rejects_same_identity_with_different_staged_content() {
        let temp = tempfile::tempdir().unwrap();
        let (bytes, proof, policy_path) = signed_marketplace_fixture(temp.path());
        let payload = tempfile::tempdir().unwrap();
        let root = poem_plugins::artifact_verification::extract_marketplace_archive(
            &bytes,
            payload.path(),
        )
        .unwrap();
        let prepared = load_plugin_source(&root).unwrap();
        let fingerprint = plugin_content_fingerprint(&root).unwrap();
        let binding = VerifiedMarketplaceCommit {
            proof: &proof,
            bytes: &bytes,
            source_url: "https://example.invalid/plugins",
            policy_path: &policy_path,
            prepared: prepared.clone(),
            fingerprint,
        };
        let stages = temp.path().join("stages");
        fs::create_dir(&stages).unwrap();
        let (staging, _) = stage_plugin_copy(&prepared, &stages).unwrap();
        fs::write(
            staging.join("index.js"),
            "unrelated payload with matching id/version",
        )
        .unwrap();
        let forged_fingerprint = plugin_content_fingerprint(&staging).unwrap();
        let error = write_install_receipt(
            &staging,
            &prepared,
            &forged_fingerprint,
            None,
            Some(&binding),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("differs from the verified archive")
        );
        assert!(!staging.exists());
    }

    #[test]
    fn forged_package_receipts_are_rejected_and_host_receipts_bind_content() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let store = temp.path().join("installed");
        write_plugin_source(&source, "receipt-test", "1.0.0", &[], Some("original"));
        fs::write(
            source.join(poem_plugins::install_receipt::FILE_NAME),
            r#"{"kind":"verified_marketplace","forged":true}"#,
        )
        .unwrap();
        let mut context = plugin_management_context(temp.path(), &store);
        assert!(load_plugin_source(&source).is_err());
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()]
            )
            .is_err()
        );
        assert!(!store.join("receipt-test").exists());
        fs::remove_file(source.join(poem_plugins::install_receipt::FILE_NAME)).unwrap();
        assert_eq!(
            inspect_plugin_provenance(&context, &load_plugin_source(&source).unwrap()).unwrap()["status"],
            "unverified_external"
        );
        render_plugin(
            &mut context,
            &["install".into(), source.display().to_string()],
        )
        .unwrap();
        let root = store.join("receipt-test");
        let receipt = poem_plugins::install_receipt::read(&root).unwrap().unwrap();
        assert!(matches!(
            receipt.source,
            poem_plugins::install_receipt::Source::Directory { .. }
        ));
        assert_eq!(
            receipt.content_sha256,
            plugin_content_fingerprint(&root).unwrap()
        );
        let plugin = load_plugin_source(&root).unwrap();
        verify_plugin_source(&context, &plugin).unwrap();
        fs::write(root.join("index.js"), "changed").unwrap();
        assert!(verify_plugin_source(&context, &plugin).is_err());
        assert!(
            !crate::runtime::discover_executable_plugins_for_runtime(&context)
                .unwrap()
                .iter()
                .any(|plugin| plugin.manifest.id == "receipt-test")
        );
        render_plugin(
            &mut context,
            &["install".into(), source.display().to_string()],
        )
        .unwrap();
        verify_plugin_source(&context, &load_plugin_source(&root).unwrap()).unwrap();
        let report =
            render_plugin(&mut context, &["provenance".into(), "receipt-test".into()]).unwrap();
        assert!(report.contains("directory"));
        assert!(!report.contains("forged"));
    }

    #[test]
    fn dependency_plan_command_is_read_only_and_uses_actual_host_version() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let mut context = plugin_management_context(temp.path(), &store);
        let path = temp.path().join("catalog.json");
        fs::write(&path,serde_json::json!({"roots":{"app":"=1.0.0"},"candidates":[{"manifest":{"name":"app","version":"1.0.0"},"source":"https://example.invalid/app.pvix","sha256":"a".repeat(64)}]}).to_string()).unwrap();
        let before = fs::read(temp.path().join(".poemrc.json")).unwrap();
        let report =
            render_plugin(&mut context, &["plan".into(), path.display().to_string()]).unwrap();
        let plan: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(plan["hostVersion"], plugin_host_version());
        assert_eq!(plan["packages"][0]["id"], "app");
        assert_eq!(plan["requiresArtifactVerification"], true);
        let verification_path = temp.path().join("verify.json");
        fs::write(
            &verification_path,
            serde_json::json!({"plan":plan,"preparedManifests":[{"name":"app","version":"1.0.0"}]})
                .to_string(),
        )
        .unwrap();
        let verified: Value = serde_json::from_str(
            &render_plugin(
                &mut context,
                &[
                    "verify-plan".into(),
                    verification_path.display().to_string(),
                ],
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(verified["manifestSetValid"], true);
        assert_eq!(verified["artifactVerificationComplete"], false);
        assert_eq!(verified["readyToApply"], false);
        assert_eq!(verified["finalDependencyOrder"], serde_json::json!(["app"]));
        assert_eq!(fs::read_dir(store).unwrap().count(), 0);
        assert_eq!(fs::read(temp.path().join(".poemrc.json")).unwrap(), before);
    }

    fn write_plugin_source(
        directory: &Path,
        id: &str,
        version: &str,
        dependencies: &[&str],
        entry_contents: Option<&str>,
    ) {
        fs::create_dir_all(directory).unwrap();
        fs::write(
            directory.join("plugin.json"),
            serde_json::json!({
                "id": id,
                "version": version,
                "entry": "index.js",
                "permissions": [],
                "dependencies": dependencies,
            })
            .to_string(),
        )
        .unwrap();
        if let Some(contents) = entry_contents {
            fs::write(directory.join("index.js"), contents).unwrap();
        }
    }

    fn plugin_management_context(root: &Path, plugins_dir: &Path) -> CliContext {
        fs::create_dir_all(plugins_dir).unwrap();
        let config_path = root.join(".poemrc.json");
        fs::write(&config_path, r#"{"language":"en"}"#).unwrap();
        let mut project = ProjectConfig::default();
        project.language = "en".to_string();
        let mut context = CliContext::snapshot().with_workspace_root(root);
        context.runtime_config = isolated_runtime_config(root, project, vec![config_path]);
        context
            .config
            .insert("plugins.dir".to_string(), plugins_dir.display().to_string());
        context
    }

    #[test]
    fn recovery_diagnostics_redact_snapshots_and_refuse_conflicting_records() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let store = root.join("installed");
        let source = root.join("source");
        write_plugin_source(&source, "base", "1.0.0", &[], Some("old"));
        let mut context = plugin_management_context(root, &store);
        render_plugin(
            &mut context,
            &["install".into(), source.display().to_string()],
        )
        .unwrap();
        fs::write(store.join("installed_plugins.json"),serde_json::json!({"version":2,"privateMarker":"DO_NOT_EXPORT_INDEX_CONTENT","plugins":{"base":[{"scope":"user","version":"1.0.0","installPath":store.join("base")}]}}).to_string()).unwrap();
        write_plugin_source(&source, "base", "2.0.0", &[], Some("new"));
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "plugin::tests::interrupted_update_fixture",
                "--nocapture",
            ])
            .env("POEM_PLUGIN_TX_ROOT", root)
            .env("POEM_PLUGIN_TX_STOP", "prepared")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(86));
        let report = inspect_plugin_recovery(&context);
        assert!(report.pending);
        assert!(!report.busy);
        assert_eq!(report.records.len(), 1);
        assert!(report.records[0].record_valid);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains("DO_NOT_EXPORT_INDEX_CONTENT"));
        assert!(!serialized.contains("index_digest"));
        assert!(!serialized.contains("previous"));
        let path = store.join(".transactions").join(&report.records[0].file);
        let original = fs::read(&path).unwrap();
        let duplicate = path.with_file_name("duplicate.json");
        fs::copy(&path, &duplicate).unwrap();
        assert_eq!(
            inspect_plugin_recovery(&context).error.as_deref(),
            Some("multiple_transactions_require_review")
        );
        assert!(
            recover_pending_transactions(&mut context)
                .unwrap_err()
                .to_string()
                .contains("Multiple")
        );
        assert!(path.exists() && duplicate.exists());
        fs::remove_file(duplicate).unwrap();
        let mut corrupted: Value = serde_json::from_slice(&original).unwrap();
        corrupted["index_digest"] = "invalid".into();
        fs::write(&path, corrupted.to_string()).unwrap();
        assert!(!inspect_plugin_recovery(&context).records[0].record_valid);
        assert!(recover_pending_transactions(&mut context).is_err());
        assert!(path.exists());
        assert_eq!(
            fs::read_to_string(store.join("base/index.js")).unwrap(),
            "old"
        );
        let mut wrong_context: Value = serde_json::from_slice(&original).unwrap();
        wrong_context["config"] = serde_json::json!({"path":root.join("different-settings.json"),"id":"base","before":{"value":"DO_NOT_EXPORT_SETTINGS_VALUE","token":"initial"},"writes":[]});
        fs::write(&path, wrong_context.to_string()).unwrap();
        let report = inspect_plugin_recovery(&context);
        assert!(!report.records[0].record_valid);
        assert_eq!(
            report.records[0].error.as_deref(),
            Some("different_settings_context")
        );
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("DO_NOT_EXPORT_SETTINGS_VALUE")
        );
        assert!(recover_pending_transactions(&mut context).is_err());
        wrong_context["config"]["path"] = crate::config::get_config_path_for_source(&context, None)
            .unwrap()
            .display()
            .to_string()
            .into();
        fs::write(&path, wrong_context.to_string()).unwrap();
        assert_eq!(
            inspect_plugin_recovery(&context).records[0]
                .error
                .as_deref(),
            Some("invalid_setting_snapshot")
        );
        assert!(recover_pending_transactions(&mut context).is_err());
        assert_eq!(
            fs::read_to_string(store.join("base/index.js")).unwrap(),
            "old"
        );
        fs::write(path, original).unwrap();
        recover_pending_transactions(&mut context).unwrap();
        assert!(!inspect_plugin_recovery(&context).pending);
    }
    #[test]
    fn recovery_fixture() {
        let Some(root) = std::env::var_os("POEM_RECOVERY_TX_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let mut context = plugin_management_context(&root, &root.join("installed"));
        recover_pending_transactions(&mut context).unwrap();
    }
    #[test]
    fn recovery_can_resume_after_repeated_crashes_and_injected_io_failures() {
        for (action, initial) in [
            ("install", "install-config"),
            ("remove", "remove-files"),
            ("update", "new-moved"),
        ] {
            let mut points = vec![
                "recover-package",
                "recover-index",
                "recover-config",
                "recover-staging",
                "recover-index-write",
                "recover-config-write",
                "recover-journal-delete",
            ];
            if action == "update" {
                points.push("recover-preserved");
            }
            for point in points {
                if action == "update" && point == "recover-config-write" {
                    continue;
                }
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path();
                let store = root.join("installed");
                let source = root.join("source");
                write_plugin_source(&source, "base", "1.0.0", &[], Some("old"));
                let mut context = plugin_management_context(root, &store);
                if action != "install" {
                    render_plugin(
                        &mut context,
                        &["install".into(), source.display().to_string()],
                    )
                    .unwrap();
                }
                let config = crate::config::get_config_path_for_source(&context, None).unwrap();
                let old_config: Value = fs::read(&config)
                    .ok()
                    .map(|bytes| serde_json::from_slice(&bytes).unwrap())
                    .unwrap_or_else(|| serde_json::json!({}));
                let old_enabled = old_config
                    .get("enabledPlugins")
                    .and_then(|v| v.get("base"))
                    .cloned();
                if action == "update" {
                    write_plugin_source(&source, "base", "2.0.0", &[], Some("new"));
                }
                let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                if action == "update" {
                    command
                        .args([
                            "--exact",
                            "plugin::tests::interrupted_update_fixture",
                            "--nocapture",
                        ])
                        .env("POEM_PLUGIN_TX_ROOT", root);
                } else {
                    command
                        .args([
                            "--exact",
                            "plugin::tests::interrupted_mutation_fixture",
                            "--nocapture",
                        ])
                        .env("POEM_MUTATION_TX_ROOT", root)
                        .env("POEM_MUTATION_TX_ACTION", action);
                }
                let output = command
                    .env("POEM_PLUGIN_TX_STOP", initial)
                    .output()
                    .unwrap();
                assert_eq!(
                    output.status.code(),
                    Some(86),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let mut recover = std::process::Command::new(std::env::current_exe().unwrap());
                recover
                    .args(["--exact", "plugin::tests::recovery_fixture", "--nocapture"])
                    .env("POEM_RECOVERY_TX_ROOT", root);
                let io = point.ends_with("write") || point.ends_with("delete");
                if io {
                    recover.env("POEM_PLUGIN_TX_IO_FAIL", point);
                } else {
                    recover.env("POEM_PLUGIN_TX_STOP", point);
                }
                let output = recover.output().unwrap();
                assert_eq!(
                    output.status.code(),
                    Some(if io { 101 } else { 86 }),
                    "{action}/{point}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(plugin_recovery_pending(&context));
                recover_pending_transactions(&mut context).unwrap();
                assert_eq!(
                    store.join("base").exists(),
                    action != "install",
                    "{action}/{point}"
                );
                if action != "install" {
                    assert_eq!(
                        fs::read_to_string(store.join("base/index.js")).unwrap(),
                        "old"
                    );
                }
                let restored: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
                assert_eq!(
                    restored
                        .get("enabledPlugins")
                        .and_then(|v| v.get("base"))
                        .cloned(),
                    old_enabled,
                    "{action}/{point}"
                );
                assert!(!plugin_recovery_pending(&context));
            }
        }
    }
    #[test]
    fn damaged_recovery_metadata_is_retained_and_cannot_change_package_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let store = root.join("installed");
        let source = root.join("source");
        write_plugin_source(&source, "base", "1.0.0", &[], Some("original"));
        let mut context = plugin_management_context(root, &store);
        render_plugin(
            &mut context,
            &["install".into(), source.display().to_string()],
        )
        .unwrap();
        let transactions = store.join(".transactions");
        fs::create_dir_all(&transactions).unwrap();
        let journal = transactions.join("broken.json");
        fs::write(&journal, b"{broken").unwrap();
        assert!(plugin_recovery_pending(&context));
        assert!(recover_pending_transactions(&mut context).is_err());
        assert!(journal.exists());
        assert_eq!(
            fs::read_to_string(store.join("base/index.js")).unwrap(),
            "original"
        );
        fs::remove_file(journal).unwrap();
        fs::remove_dir(&transactions).unwrap();
        fs::write(&transactions, b"not a directory").unwrap();
        assert!(plugin_recovery_pending(&context));
        assert!(recover_pending_transactions(&mut context).is_err());
        assert!(crate::runtime::discover_executable_plugins_for_runtime(&context).is_err());
    }
    #[test]
    fn interrupted_mutation_fixture() {
        let Some(root) = std::env::var_os("POEM_MUTATION_TX_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let mut context = plugin_management_context(&root, &root.join("installed"));
        crate::settings_path::reload_context_after_settings_commit(&mut context).unwrap();
        let action = std::env::var("POEM_MUTATION_TX_ACTION").unwrap();
        let args = if action == "install" {
            vec![action, root.join("source").display().to_string()]
        } else {
            vec![action, "base".into()]
        };
        render_plugin(&mut context, &args).unwrap();
        panic!("checkpoint did not terminate child");
    }
    #[test]
    fn interrupted_install_remove_and_toggle_restore_only_their_setting_key() {
        for (action, checkpoints) in [
            (
                "install",
                vec!["install-prepared", "install-files", "install-config"],
            ),
            (
                "remove",
                vec![
                    "remove-prepared",
                    "remove-config",
                    "remove-files",
                    "remove-index",
                ],
            ),
            ("disable", vec!["toggle-prepared", "toggle-config"]),
            (
                "import",
                vec!["import-prepared", "import-files", "import-index"],
            ),
        ] {
            for checkpoint in checkpoints {
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path();
                let store = root.join("installed");
                let source = root.join("source");
                write_plugin_source(&source, "base", "1.0.0", &[], Some("old"));
                let mut context = plugin_management_context(root, &store);
                if !matches!(action, "install" | "import") {
                    render_plugin(
                        &mut context,
                        &["install".into(), source.display().to_string()],
                    )
                    .unwrap();
                }
                if action == "import" {
                    fs::write(store.join("installed_plugins.json"),serde_json::json!({"version":2,"plugins":{"base":[{"scope":"user","version":"1.0.0","installPath":source}]}}).to_string()).unwrap();
                }
                let old_index = fs::read(store.join("installed_plugins.json")).ok();
                let config_path =
                    crate::config::get_config_path_for_source(&context, None).unwrap();
                let before = fs::read(&config_path)
                    .ok()
                    .map(|bytes| serde_json::from_slice::<Value>(&bytes).unwrap())
                    .unwrap_or_else(|| serde_json::json!({}));
                let old = before
                    .get("enabledPlugins")
                    .and_then(|v| v.get("base"))
                    .cloned();
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "plugin::tests::interrupted_mutation_fixture",
                        "--nocapture",
                    ])
                    .env("POEM_MUTATION_TX_ROOT", root)
                    .env("POEM_MUTATION_TX_ACTION", action)
                    .env("POEM_PLUGIN_TX_STOP", checkpoint)
                    .output()
                    .unwrap();
                assert_eq!(
                    output.status.code(),
                    Some(86),
                    "{checkpoint}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                // Concurrent unrelated edits must survive targeted recovery.
                poem_config::commands::mutate_json_config_atomic(&config_path, |value| {
                    value.insert("theme".into(), "recovery-theme".into());
                    value
                        .entry("enabledPlugins")
                        .or_insert_with(|| serde_json::json!({}))["other"] = true.into();
                    Ok(())
                })
                .unwrap();
                assert_eq!(recover_pending_transactions(&mut context).unwrap(), 1);
                assert_eq!(
                    store.join("base").exists(),
                    !matches!(action, "install" | "import"),
                    "{checkpoint}"
                );
                if !matches!(action, "install" | "import") {
                    assert_eq!(
                        fs::read_to_string(store.join("base/index.js")).unwrap(),
                        "old"
                    );
                }
                let recovered: Value =
                    serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
                assert_eq!(
                    recovered
                        .get("enabledPlugins")
                        .and_then(|v| v.get("base"))
                        .cloned(),
                    old,
                    "{checkpoint}"
                );
                assert_eq!(recovered["enabledPlugins"]["other"], true);
                assert_eq!(recovered["theme"], "recovery-theme");
                assert_eq!(
                    fs::read(store.join("installed_plugins.json")).ok(),
                    old_index,
                    "{checkpoint}"
                );
                assert!(source.join("index.js").is_file());
                assert!(!plugin_recovery_pending(&context));
                render_plugin(&mut context, &["recover".into()]).unwrap();
            }
        }
    }
    #[test]
    fn interrupted_update_fixture() {
        let Some(root) = std::env::var_os("POEM_PLUGIN_TX_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let mut context = plugin_management_context(&root, &root.join("installed"));
        render_plugin(
            &mut context,
            &[
                "update".into(),
                "base".into(),
                root.join("source").display().to_string(),
            ],
        )
        .unwrap();
        panic!("fault checkpoint did not terminate child");
    }
    #[test]
    fn native_keep_current_reapproval_reaches_cli_and_history_preserves_later_work() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let store = root.join("installed");
        let source = root.join("source");
        write_plugin_source(&source, "base", "1.0.0", &[], Some("original content"));
        let mut context = plugin_management_context(root, &store);
        render_plugin(
            &mut context,
            &["install".into(), source.display().to_string()],
        )
        .unwrap();
        let store = fs::canonicalize(store).unwrap();
        let target = store.join("base");
        let config = crate::config::get_config_path_for_source(&context, None).unwrap();
        let before =
            poem_config::commands::read_plugin_setting_snapshots(&config, &["base".into()])
                .unwrap()
                .remove(0);
        let journal=serde_json::to_vec(&serde_json::json!({"version":3,"target":target,"staging":store.join(".install-base-review"),"recovery":store.join(".trash/base-review"),"old_fingerprint":plugin_content_fingerprint(&target).unwrap(),"new_fingerprint":null,"config":{"path":config,"id":"base","before":before,"writes":[]},"index":null,"index_digest":null})).unwrap();
        fs::create_dir_all(store.join(".transactions")).unwrap();
        let path = store
            .join(".transactions")
            .join(format!("{}.json", Uuid::new_v4()));
        fs::write(&path, &journal).unwrap();
        let token = preview_legacy_plugin_repair(&context)
            .unwrap()
            .review_token
            .unwrap();
        {
            let lock = existing_repair_lock(&store).unwrap();
            let fence = crate::plugin_repair_archive::stage_with_held_lock(
                &store,
                &context.workspace_root,
                Some(&config),
                &token,
                &lock,
            )
            .unwrap();
            crate::plugin_repair_fence::create_with_held_lock(
                &store,
                &context.workspace_root,
                &lock,
                &fence,
            )
            .unwrap();
        }
        {
            let mut writer =
                poem_config::commands::PluginSettingGuard::lock(&config, "base").unwrap();
            let snapshot = writer.snapshot().unwrap();
            let update = writer.prepare(snapshot.value);
            writer.publish_prepared(&update, || Ok(())).unwrap();
        }
        let settings = fs::read(&config).unwrap();
        let index = fs::read(store.join("installed_plugins.json")).ok();
        let plan = preview_legacy_plugin_repair(&context).unwrap();
        assert!(plan.can_apply);
        let renewed = plan.review_token.unwrap();
        assert_eq!(plan.reapproval.unwrap().management_token, renewed);
        assert_ne!(renewed, token);
        context.allow_write = false;
        assert!(!preview_legacy_plugin_repair(&context).unwrap().can_apply);
        assert!(apply_legacy_plugin_repair(&mut context, &renewed, true).is_err());
        context.allow_write = true;
        assert!(apply_legacy_plugin_repair(&mut context, &renewed, false).is_err());
        assert!(apply_legacy_plugin_repair(&mut context, &token, true).is_err());
        crate::run_cli(
            crate::CliCommand::PluginRepairApply {
                review_token: renewed.clone(),
                confirm_keep_current: true,
            },
            &mut context,
        )
        .unwrap();
        assert!(!plugin_recovery_pending(&context));
        assert_eq!(fs::read(&config).unwrap(), settings);
        assert_eq!(fs::read(store.join("installed_plugins.json")).ok(), index);
        assert!(
            apply_legacy_plugin_repair(&mut context, &renewed, true)
                .unwrap()
                .historical
        );
        fs::write(&path, &journal).unwrap();
        assert!(
            apply_legacy_plugin_repair(&mut context, &renewed, true)
                .unwrap()
                .historical
        );
        assert_eq!(fs::read(&path).unwrap(), journal);
        assert_eq!(fs::read(&config).unwrap(), settings);
    }
    #[test]
    fn native_keep_current_repair_requires_confirmation_and_write_access_and_reaches_cli() {
        for (resume, indexed) in [(false, false), (true, false), (false, true), (true, true)] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let store = root.join("installed");
            let source = root.join("source");
            write_plugin_source(&source, "base", "1.0.0", &[], Some("original content"));
            let mut context = plugin_management_context(root, &store);
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()],
            )
            .unwrap();
            let store = fs::canonicalize(&store).unwrap();
            let target = store.join("base");
            if indexed {
                fs::write(store.join("installed_plugins.json"),serde_json::to_vec(&serde_json::json!({"version":2,"plugins":{"base":[{"scope":"user","version":"1.0.0","installPath":target}]}})).unwrap()).unwrap();
            }
            let config = crate::config::get_config_path_for_source(&context, None).unwrap();
            let config_bytes = fs::read(&config).unwrap();
            let index_bytes = fs::read(store.join("installed_plugins.json")).ok();
            let fingerprint = plugin_content_fingerprint(&target).unwrap();
            let before =
                poem_config::commands::read_plugin_setting_snapshots(&config, &["base".into()])
                    .unwrap()
                    .remove(0);
            let name = format!("{}.json", Uuid::new_v4());
            let bytes=serde_json::to_vec(&serde_json::json!({"version":3,"target":target,"staging":store.join(".install-base-repair"),"recovery":store.join(".trash/base-repair"),"old_fingerprint":fingerprint,"new_fingerprint":null,"config":{"path":config,"id":"base","before":before,"writes":[]},"index":null,"index_digest":null})).unwrap();
            fs::create_dir_all(store.join(".transactions")).unwrap();
            fs::write(store.join(".transactions").join(&name), &bytes).unwrap();
            let plan = preview_legacy_plugin_repair(&context).unwrap();
            assert!(plan.can_apply);
            let token = plan.review_token.unwrap();
            assert!(apply_legacy_plugin_repair(&mut context, &token, false).is_err());
            context.allow_write = false;
            assert!(!preview_legacy_plugin_repair(&context).unwrap().can_apply);
            assert!(matches!(
                apply_legacy_plugin_repair(&mut context, &token, true),
                Err(CliError::PermissionDenied)
            ));
            context.allow_write = true;
            assert!(apply_legacy_plugin_repair(&mut context, &"0".repeat(64), true).is_err());
            assert!(!store.join(".repair-evidence").exists());
            if resume {
                let lock = existing_repair_lock(&store).unwrap();
                let fence = crate::plugin_repair_archive::stage_with_held_lock(
                    &store,
                    &context.workspace_root,
                    Some(&config),
                    &token,
                    &lock,
                )
                .unwrap();
                crate::plugin_repair_fence::create_with_held_lock(
                    &store,
                    &context.workspace_root,
                    &lock,
                    &fence,
                )
                .unwrap();
                drop(lock);
                let plan = preview_legacy_plugin_repair(&context).unwrap();
                assert!(plan.can_apply);
                assert!(plan.repair_id.is_some());
                assert_eq!(plan.review_token.as_ref(), Some(&token));
            }
            crate::run_cli(crate::CliCommand::PluginRepairPreview, &mut context).unwrap();
            crate::run_cli(
                crate::CliCommand::PluginRepairApply {
                    review_token: token.clone(),
                    confirm_keep_current: true,
                },
                &mut context,
            )
            .unwrap();
            assert!(!plugin_recovery_pending(&context));
            assert!(!store.join(".transactions").join(&name).exists());
            assert_eq!(fs::read(&config).unwrap(), config_bytes);
            assert_eq!(
                fs::read(store.join("installed_plugins.json")).ok(),
                index_bytes
            );
            assert_eq!(plugin_content_fingerprint(&target).unwrap(), fingerprint);
            let archive = fs::read_dir(store.join(".repair-evidence"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert!(archive.join("completed.json").exists());
            assert_eq!(
                fs::read(archive.join("journals").join(name)).unwrap(),
                bytes
            );
            assert!(
                context
                    .mcp_runtime
                    .lock()
                    .unwrap()
                    .active_provider_leases()
                    .is_empty()
            );
            let acknowledgement = apply_legacy_plugin_repair(&mut context, &token, true).unwrap();
            assert!(acknowledgement.completed && acknowledgement.historical);
            assert_eq!(acknowledgement.evidence_directory, archive);
            assert_eq!(
                fs::read_dir(store.join(".repair-evidence"))
                    .unwrap()
                    .count(),
                1,
                "retries must not create duplicate evidence"
            );
            assert_eq!(fs::read(&config).unwrap(), config_bytes);
            assert_eq!(
                fs::read(store.join("installed_plugins.json")).ok(),
                index_bytes
            );
            let next_name = format!("{}.json", Uuid::new_v4());
            let next_path = store.join(".transactions").join(next_name);
            fs::write(&next_path, &bytes).unwrap();
            assert!(
                apply_legacy_plugin_repair(&mut context, &token, true)
                    .unwrap()
                    .historical
            );
            assert_eq!(
                fs::read(&next_path).unwrap(),
                bytes,
                "historical acknowledgement must leave a new transaction alone"
            );
            let next_plan = preview_legacy_plugin_repair(&context).unwrap();
            let next_token = next_plan.review_token.unwrap();
            let next_fence = {
                let lock = existing_repair_lock(&store).unwrap();
                let fence = crate::plugin_repair_archive::stage_with_held_lock(
                    &store,
                    &context.workspace_root,
                    Some(&config),
                    &next_token,
                    &lock,
                )
                .unwrap();
                crate::plugin_repair_fence::create_with_held_lock(
                    &store,
                    &context.workspace_root,
                    &lock,
                    &fence,
                )
                .unwrap();
                fence
            };
            assert!(
                apply_legacy_plugin_repair(&mut context, &token, true).is_err(),
                "an old token cannot clear a new repair fence"
            );
            assert_eq!(
                crate::plugin_repair_fence::inspect(&store, &context.workspace_root).unwrap(),
                Some(next_fence)
            );
            assert_eq!(fs::read(&next_path).unwrap(), bytes);
        }
    }
    #[test]
    fn recovery_rejects_concurrent_same_value_and_aba_writers_before_package_changes() {
        for edits in [vec![false], vec![true, false]] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let store = root.join("installed");
            let source = root.join("source");
            write_plugin_source(&source, "base", "1.0.0", &[], Some("old"));
            let mut context = plugin_management_context(root, &store);
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()],
            )
            .unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "plugin::tests::interrupted_mutation_fixture",
                    "--nocapture",
                ])
                .env("POEM_MUTATION_TX_ROOT", root)
                .env("POEM_MUTATION_TX_ACTION", "remove")
                .env("POEM_PLUGIN_TX_STOP", "remove-files")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(86));
            assert!(!store.join("base").exists());
            for enabled in edits {
                write_plugin_enabled(&mut context, "base", enabled).unwrap();
            }
            let path = crate::config::get_config_path_for_source(&context, None).unwrap();
            let settings = fs::read(&path).unwrap();
            let index = fs::read(store.join("installed_plugins.json")).ok();
            let error = recover_pending_transactions(&mut context)
                .unwrap_err()
                .to_string();
            assert!(error.contains("settings_conflict"), "{error}");
            assert!(!store.join("base").exists());
            assert_eq!(fs::read(&path).unwrap(), settings);
            assert_eq!(fs::read(store.join("installed_plugins.json")).ok(), index);
            let report = inspect_plugin_recovery(&context);
            assert_eq!(
                report.records[0].error.as_deref(),
                Some("settings_conflict")
            );
            assert!(report.records[0].record_valid);
            assert_eq!(report.records[0].kind, "single");
            assert!(report.records[0].can_preserve_settings);
            let diagnostic = serde_json::to_value(&report).unwrap();
            assert_eq!(diagnostic["records"][0]["canPreserveSettings"], true);
            crate::run_cli(crate::CliCommand::PluginRecoveryStatus, &mut context).unwrap();
            assert_eq!(fs::read(&path).unwrap(), settings);
            assert_eq!(fs::read(store.join("installed_plugins.json")).ok(), index);
            assert!(
                !store.join("base").exists(),
                "diagnostics must not attempt rollback"
            );
            crate::run_cli(
                crate::CliCommand::PluginRecoverPreserveSetting,
                &mut context,
            )
            .unwrap();
            assert_eq!(
                fs::read_to_string(store.join("base/index.js")).unwrap(),
                "old"
            );
            assert_eq!(fs::read(&path).unwrap(), settings);
            assert!(!plugin_recovery_pending(&context));
        }
    }
    #[test]
    fn prepared_setting_writes_and_recovery_survive_each_metadata_window() {
        for point in ["config-planned", "config-versioned", "install-config"] {
            for recovery_point in [
                "recover-config-planned",
                "recover-config-versioned",
                "recover-config",
            ] {
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path();
                let store = root.join("installed");
                let source = root.join("source");
                write_plugin_source(&source, "base", "1.0.0", &[], Some("new"));
                let mut context = plugin_management_context(root, &store);
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "plugin::tests::interrupted_mutation_fixture",
                        "--nocapture",
                    ])
                    .env("POEM_MUTATION_TX_ROOT", root)
                    .env("POEM_MUTATION_TX_ACTION", "install")
                    .env("POEM_PLUGIN_TX_STOP", point)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(86));
                if point == "install-config" {
                    let output = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "plugin::tests::recovery_fixture", "--nocapture"])
                        .env("POEM_RECOVERY_TX_ROOT", root)
                        .env("POEM_PLUGIN_TX_STOP", recovery_point)
                        .output()
                        .unwrap();
                    assert_eq!(output.status.code(), Some(86), "{recovery_point}");
                }
                assert_eq!(recover_pending_transactions(&mut context).unwrap(), 1);
                assert!(!store.join("base").exists());
                let path = crate::config::get_config_path_for_source(&context, None).unwrap();
                let value: Value = fs::read(&path)
                    .ok()
                    .map(|bytes| serde_json::from_slice(&bytes).unwrap())
                    .unwrap_or_else(|| serde_json::json!({}));
                assert!(
                    value
                        .get("enabledPlugins")
                        .and_then(|map| map.get("base"))
                        .is_none()
                );
                assert!(!plugin_recovery_pending(&context));
            }
        }
    }
    #[test]
    fn interrupted_updates_restore_package_and_index_at_every_commit_boundary() {
        for checkpoint in ["prepared", "old-moved", "new-moved", "index-written"] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let store = root.join("installed");
            let source = root.join("source");
            write_plugin_source(&source, "base", "1.0.0", &[], Some("old"));
            let mut context = plugin_management_context(root, &store);
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()],
            )
            .unwrap();
            let index=serde_json::json!({"version":2,"plugins":{"base":[{"scope":"user","version":"1.0.0","installPath":store.join("base")}]}}).to_string();
            fs::write(store.join("installed_plugins.json"), &index).unwrap();
            write_plugin_source(&source, "base", "2.0.0", &[], Some("new"));
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "plugin::tests::interrupted_update_fixture",
                    "--nocapture",
                ])
                .env("POEM_PLUGIN_TX_ROOT", root)
                .env("POEM_PLUGIN_TX_STOP", checkpoint)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(86),
                "{checkpoint}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(plugin_recovery_pending(&context), "{checkpoint}");
            assert!(crate::runtime::discover_executable_plugins_for_runtime(&context).is_err());
            render_plugin(&mut context, &["recover".into()]).unwrap();
            assert!(!plugin_recovery_pending(&context));
            assert_eq!(
                fs::read_to_string(store.join("base/index.js")).unwrap(),
                "old",
                "{checkpoint}"
            );
            assert_eq!(
                fs::read_to_string(store.join("installed_plugins.json")).unwrap(),
                index,
                "{checkpoint}"
            );
            render_plugin(&mut context, &["recover".into()]).unwrap();
            assert_eq!(
                PluginDiscovery::discover_plugin_dir(&store.join("base"))
                    .unwrap()
                    .manifest
                    .version,
                "1.0.0"
            );
        }
    }
    #[test]
    fn incompatible_local_and_pvix_install_are_rejected_before_commit() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("future");
        let store = temp.path().join("installed");
        write_plugin_source(&source, "future", "1.0.0", &[], Some("entry"));
        let mut value: Value =
            serde_json::from_str(&fs::read_to_string(source.join("plugin.json")).unwrap()).unwrap();
        value["minHostVersion"] = serde_json::json!("999.0.0");
        fs::write(source.join("plugin.json"), value.to_string()).unwrap();
        let mut context = plugin_management_context(temp.path(), &store);
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()]
            )
            .unwrap_err()
            .to_string()
            .contains("requires host")
        );
        assert!(!store.join("future").exists());
        let discovered = PluginDiscovery::discover_plugin_dir(&source).unwrap();
        let archive = temp.path().join("future.pvix");
        let manifest = poem_plugins::pvix::PvixManifest::from_plugin_manifest(&discovered.manifest);
        poem_plugins::pvix::pack_directory(&source, &archive, &manifest).unwrap();
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), archive.display().to_string()]
            )
            .is_err()
        );
        assert!(!store.join("future").exists());
    }
    #[test]
    fn unsupported_host_capability_blocks_directory_pvix_and_enable() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let source = temp.path().join("source");
        write_plugin_source(&source, "future-capability", "1.0.0", &[], Some("entry"));
        let mut value: Value =
            serde_json::from_str(&fs::read_to_string(source.join("plugin.json")).unwrap()).unwrap();
        value["requiredCapabilities"] = serde_json::json!(["method:future.api"]);
        fs::write(source.join("plugin.json"), value.to_string()).unwrap();
        let mut context = plugin_management_context(temp.path(), &store);
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()]
            )
            .unwrap_err()
            .to_string()
            .contains("future.api")
        );
        assert!(!store.join("future-capability").exists());
        let discovered = PluginDiscovery::discover_plugin_dir(&source).unwrap();
        let archive = temp.path().join("future.pvix");
        poem_plugins::pvix::pack_directory(
            &source,
            &archive,
            &poem_plugins::pvix::PvixManifest::from_plugin_manifest(&discovered.manifest),
        )
        .unwrap();
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), archive.display().to_string()]
            )
            .unwrap_err()
            .to_string()
            .contains("future.api")
        );
        copy_tree(&source, &store.join("future-capability")).unwrap();
        assert!(
            render_plugin(&mut context, &["enable".into(), "future-capability".into()])
                .unwrap_err()
                .to_string()
                .contains("future.api")
        );
        assert!(context.runtime_config.project.enabled_plugins.is_empty());
        context.runtime_config.project.enabled_plugins = vec!["future-capability".into()];
        assert!(
            crate::runtime::discover_executable_plugins_for_runtime(&context)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::runtime::discover_plugins_for_runtime(&context)
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn dependency_ranges_prevent_bad_install_and_breaking_update() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let base = temp.path().join("base");
        let consumer = temp.path().join("consumer");
        write_plugin_source(&base, "base", "1.0.0", &[], Some("one"));
        write_plugin_source(
            &consumer,
            "consumer",
            "1.0.0",
            &["base@^2.0.0"],
            Some("consumer"),
        );
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".into(), base.display().to_string()],
        )
        .unwrap();
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), consumer.display().to_string()]
            )
            .is_err()
        );
        assert!(!store.join("consumer").exists());
        write_plugin_source(&base, "base", "2.0.0", &[], Some("two"));
        render_plugin(
            &mut context,
            &["update".into(), "base".into(), base.display().to_string()],
        )
        .unwrap();
        render_plugin(
            &mut context,
            &["install".into(), consumer.display().to_string()],
        )
        .unwrap();
        write_plugin_source(&base, "base", "3.0.0", &[], Some("three"));
        assert!(
            render_plugin(
                &mut context,
                &["update".into(), "base".into(), base.display().to_string()]
            )
            .is_err()
        );
        assert_eq!(
            PluginDiscovery::discover_plugin_dir(&store.join("base"))
                .unwrap()
                .manifest
                .version,
            "2.0.0"
        );
    }
    #[test]
    fn execution_blocks_transitive_disabled_dependencies_but_management_keeps_them_visible() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        write_plugin_source(&store.join("base"), "base", "1.0.0", &[], Some("base"));
        write_plugin_source(
            &store.join("middle"),
            "middle",
            "1.0.0",
            &["base@^1"],
            Some("middle"),
        );
        write_plugin_source(
            &store.join("consumer"),
            "consumer",
            "1.0.0",
            &["middle@^1"],
            Some("consumer"),
        );
        write_plugin_source(
            &store.join("independent"),
            "independent",
            "1.0.0",
            &[],
            Some("independent"),
        );
        let mut context = plugin_management_context(temp.path(), &store);
        context.runtime_config.project.enabled_plugins = vec![
            "base".into(),
            "middle".into(),
            "consumer".into(),
            "independent".into(),
        ];
        assert_eq!(
            crate::runtime::discover_executable_plugins_for_runtime(&context)
                .unwrap()
                .len(),
            4
        );
        context
            .runtime_config
            .project
            .enabled_plugins
            .retain(|id| id != "base");
        assert_eq!(
            crate::runtime::discover_plugins_for_runtime(&context)
                .unwrap()
                .len(),
            4
        );
        let active = crate::runtime::discover_executable_plugins_for_runtime(&context).unwrap();
        assert_eq!(
            active
                .iter()
                .map(|p| p.manifest.id.as_str())
                .collect::<Vec<_>>(),
            vec!["independent"]
        );
        assert!(
            render_plugin(&mut context, &["enable".into(), "consumer".into()])
                .unwrap_err()
                .to_string()
                .contains("base")
        );
        let report = crate::runtime::plugin_discovery_report_for_runtime(&context).unwrap();
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.message.contains("consumer") && d.message.contains("base"))
        );
    }
    #[test]
    fn update_cannot_introduce_dependency_cycles() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let base = temp.path().join("base");
        let app = temp.path().join("app");
        write_plugin_source(&base, "base", "1.0.0", &[], Some("original"));
        write_plugin_source(&app, "app", "1.0.0", &["base@^1"], Some("app"));
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".into(), base.display().to_string()],
        )
        .unwrap();
        render_plugin(&mut context, &["install".into(), app.display().to_string()]).unwrap();
        write_plugin_source(&base, "base", "1.1.0", &["app@^1"], Some("cycle"));
        assert!(
            render_plugin(
                &mut context,
                &["update".into(), "base".into(), base.display().to_string()]
            )
            .unwrap_err()
            .to_string()
            .contains("cycle")
        );
        assert_eq!(
            fs::read_to_string(store.join("base/index.js")).unwrap(),
            "original"
        );
    }

    #[test]
    fn repeated_local_install_is_idempotent_and_updates_without_reenabling() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let source = temp.path().join("source");
        let mut context = plugin_management_context(temp.path(), &store);
        write_plugin_source(&source, "poemppt", "1.0.0", &[], Some("first"));
        let install = vec!["install".into(), source.display().to_string()];
        render_plugin(&mut context, &install).unwrap();
        assert!(
            render_plugin(&mut context, &install)
                .unwrap()
                .contains("up-to-date")
        );
        render_plugin(&mut context, &["disable".into(), "poemppt".into()]).unwrap();
        write_plugin_source(&source, "poemppt", "1.1.0", &[], Some("updated"));
        let result = render_plugin(&mut context, &install).unwrap();
        assert!(result.contains("updated"));
        assert_eq!(
            fs::read_to_string(store.join("poemppt/index.js")).unwrap(),
            "updated"
        );
        assert!(
            !context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"poemppt".to_string())
        );
        write_plugin_source(&source, "poemppt", "1.0.0", &[], Some("old"));
        assert!(
            render_plugin(&mut context, &install)
                .unwrap_err()
                .to_string()
                .contains("downgrade")
        );
        assert_eq!(
            fs::read_to_string(store.join("poemppt/index.js")).unwrap(),
            "updated"
        );
    }

    #[test]
    fn newer_install_replaces_a_copy_that_lives_outside_the_active_store() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let source = temp.path().join("source");
        let mut context = plugin_management_context(temp.path(), &store);
        // The workspace-local legacy store is scanned next to the active one.
        let legacy = poem_config::cache_migration::workspace_plugins_directory(temp.path());
        write_plugin_source(
            &legacy.join("poemppt"),
            "poemppt",
            "1.0.0",
            &[],
            Some("legacy"),
        );
        context.config.remove("plugins.dir");
        context
            .config
            .insert("plugins.dir".to_string(), store.display().to_string());
        write_plugin_source(&source, "poemppt", "1.1.0", &[], Some("new"));
        let install = vec!["install".into(), source.display().to_string()];
        let result = render_plugin(&mut context, &install);
        let result = result.unwrap();
        assert!(
            result.contains("plugin: installed") || result.contains("plugin: updated"),
            "{result}"
        );
        assert_eq!(
            fs::read_to_string(store.join("poemppt/index.js")).unwrap(),
            "new"
        );
        // Running the same install again must not create a second copy or fail as ambiguous.
        assert!(
            render_plugin(&mut context, &install)
                .unwrap()
                .contains("up-to-date")
        );
    }

    #[test]
    fn repeated_pvix_install_does_not_report_a_single_match_as_ambiguous() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let source = temp.path().join("source");
        let mut context = plugin_management_context(temp.path(), &store);
        write_plugin_source(&source, "poemppt", "1.0.0", &[], Some("first"));
        let archive = temp.path().join("poemppt.pvix");
        let plugin = PluginDiscovery::discover_plugin_dir(&source).unwrap();
        let manifest = poem_plugins::pvix::PvixManifest::from_plugin_manifest(&plugin.manifest);
        poem_plugins::pvix::pack_directory(&source, &archive, &manifest).unwrap();
        let args = vec!["install".into(), archive.display().to_string()];
        render_plugin(&mut context, &args).unwrap();
        assert!(
            render_plugin(&mut context, &args)
                .unwrap()
                .contains("up-to-date")
        );
    }

    #[test]
    fn standalone_text_skill_installs_updates_and_disables_through_shared_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("text-helper");
        let store = temp.path().join("installed");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("SKILL.md"), "First instruction").unwrap();
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".into(), source.display().to_string()],
        )
        .unwrap();
        let installed = crate::runtime::discover_plugins_for_runtime(&context).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].manifest.id, "text-helper");
        assert!(installed[0].manifest.entry.is_empty());
        let report = render_plugin(&mut context, &["doctor".into(), "text-helper".into()]).unwrap();
        assert!(report.contains("declarative"));
        fs::write(source.join("SKILL.md"), "Final instruction").unwrap();
        let updated = render_plugin(
            &mut context,
            &[
                "update".into(),
                "text-helper".into(),
                source.display().to_string(),
            ],
        )
        .unwrap();
        assert!(updated.contains("updated"));
        assert_eq!(
            fs::read_to_string(store.join("text-helper/SKILL.md")).unwrap(),
            "Final instruction"
        );
        render_plugin(&mut context, &["disable".into(), "text-helper".into()]).unwrap();
        assert!(
            !context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"text-helper".to_string())
        );
    }

    #[test]
    fn stale_gui_cli_context_does_not_overwrite_other_plugin_toggles() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        write_plugin_source(&store.join("one"), "one", "1.0.0", &[], Some("one"));
        write_plugin_source(&store.join("two"), "two", "1.0.0", &[], Some("two"));
        let mut first = plugin_management_context(temp.path(), &store);
        let mut second = first.clone();
        render_plugin(&mut first, &["enable".into(), "one".into()]).unwrap();
        render_plugin(&mut second, &["enable".into(), "two".into()]).unwrap();
        let persisted: Value = serde_json::from_str(
            &fs::read_to_string(crate::config::get_config_path_for_source(&second, None).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["enabledPlugins"]["one"], true);
        assert_eq!(persisted["enabledPlugins"]["two"], true);
    }

    #[test]
    fn checked_package_toggle_denial_preserves_setting_and_can_recover() {
        for denied_at in [5, 6] {
            let temp = tempfile::tempdir().unwrap();
            let store = temp.path().join("installed");
            write_plugin_source(&store.join("one"), "one", "1.0.0", &[], Some("one"));
            let mut context = plugin_management_context(temp.path(), &store);
            render_plugin(&mut context, &["enable".into(), "one".into()]).unwrap();
            let path = crate::config::get_config_path_for_source(&context, None).unwrap();
            let before = fs::read(&path).unwrap();
            let calls = std::cell::Cell::new(0);
            let error = render_plugin_toggle_checked(&mut context, "one", false, || {
                calls.set(calls.get() + 1);
                if calls.get() == denied_at {
                    Err("authority revoked before commit".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert!(error.to_string().contains("authority revoked"));
            assert_eq!(calls.get(), denied_at);
            assert_eq!(fs::read(&path).unwrap(), before);
            render_plugin(&mut context, &["disable".into(), "one".into()]).unwrap();
            let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(value["enabledPlugins"]["one"], false);
            assert!(!inspect_plugin_recovery(&context).pending);
        }
    }

    #[test]
    fn checked_package_removal_stops_before_file_move_and_recovers_prior_state() {
        for denied_at in [5, 8, 9, 10] {
            let temp = tempfile::tempdir().unwrap();
            let store = temp.path().join("installed");
            write_plugin_source(&store.join("one"), "one", "1.0.0", &[], Some("one"));
            let mut context = plugin_management_context(temp.path(), &store);
            render_plugin(&mut context, &["enable".into(), "one".into()]).unwrap();
            let index_path = store.join("installed_plugins.json");
            let index_before=serde_json::json!({"version":2,"marker":"preserved","plugins":{"one":[{"scope":"user","version":"1.0.0","installPath":store.join("one")}]}}).to_string();
            fs::write(&index_path, &index_before).unwrap();
            let path = crate::config::get_config_path_for_source(&context, None).unwrap();
            let before = fs::read(&path).unwrap();
            let calls = std::cell::Cell::new(0);
            let error = render_plugin_remove_checked(&mut context, "one", || {
                calls.set(calls.get() + 1);
                if calls.get() == denied_at {
                    Err("removal authority revoked".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert!(error.to_string().contains("authority revoked"));
            assert_eq!(calls.get(), denied_at);
            assert_eq!(store.join("one").is_dir(), denied_at <= 8);
            if denied_at == 5 {
                assert_eq!(fs::read(&path).unwrap(), before);
            }
            assert!(inspect_plugin_recovery(&context).pending);
            render_plugin(&mut context, &["recover".into()]).unwrap();
            let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(value["enabledPlugins"]["one"], true);
            assert!(store.join("one").is_dir());
            assert!(!inspect_plugin_recovery(&context).pending);
            assert_eq!(fs::read_to_string(index_path).unwrap(), index_before);
        }
    }

    #[test]
    fn checked_install_and_reinstall_stop_forward_publication_and_recover() {
        for denied_at in 3..=8 {
            let temp = tempfile::tempdir().unwrap();
            let store = temp.path().join("installed");
            let source = temp.path().join("source");
            write_plugin_source(&source, "one", "1.0.0", &[], Some("old"));
            let mut context = plugin_management_context(temp.path(), &store);
            let calls = std::cell::Cell::new(0);
            assert!(
                render_plugin_install_checked(&mut context, &source, || {
                    calls.set(calls.get() + 1);
                    if calls.get() == denied_at {
                        Err("installation authority revoked".into())
                    } else {
                        Ok(())
                    }
                })
                .unwrap_err()
                .to_string()
                .contains("authority revoked")
            );
            assert_eq!(calls.get(), denied_at);
            assert!(inspect_plugin_recovery(&context).pending);
            render_plugin(&mut context, &["recover".into()]).unwrap();
            assert!(!store.join("one").exists());
            assert!(!inspect_plugin_recovery(&context).pending);
            let path = crate::config::get_config_path_for_source(&context, None).unwrap();
            let value: Value = if path.exists() {
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
            } else {
                serde_json::json!({})
            };
            assert!(
                value
                    .get("enabledPlugins")
                    .and_then(|entries| entries.get("one"))
                    .is_none()
            );
        }
        for denied_at in 4..=8 {
            let temp = tempfile::tempdir().unwrap();
            let store = temp.path().join("installed");
            let source = temp.path().join("source");
            write_plugin_source(&source, "one", "1.0.0", &[], Some("old"));
            let mut context = plugin_management_context(temp.path(), &store);
            render_plugin_install_checked(&mut context, &source, || Ok(())).unwrap();
            write_plugin_source(&source, "one", "2.0.0", &[], Some("new"));
            let calls = std::cell::Cell::new(0);
            assert!(
                render_plugin_install_checked(&mut context, &source, || {
                    calls.set(calls.get() + 1);
                    if calls.get() == denied_at {
                        Err("update authority revoked".into())
                    } else {
                        Ok(())
                    }
                })
                .unwrap_err()
                .to_string()
                .contains("authority revoked")
            );
            assert_eq!(calls.get(), denied_at);
            assert!(inspect_plugin_recovery(&context).pending);
            render_plugin(&mut context, &["recover".into()]).unwrap();
            let restored = PluginDiscovery::discover_plugin_dir(&store.join("one")).unwrap();
            assert_eq!(restored.manifest.version, "1.0.0");
            assert!(!inspect_plugin_recovery(&context).pending);
        }
    }

    #[test]
    fn concurrent_plugin_settings_mutations_preserve_all_keys() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let context = plugin_management_context(temp.path(), &store);
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for n in 0..8 {
                let mut context = context.clone();
                handles.push(scope.spawn(move || {
                    write_plugin_enabled(&mut context, &format!("plugin-{n}"), true).unwrap()
                }));
            }
            for handle in handles {
                handle.join().unwrap();
            }
        });
        let persisted: Value = serde_json::from_str(
            &fs::read_to_string(crate::config::get_config_path_for_source(&context, None).unwrap())
                .unwrap(),
        )
        .unwrap();
        for n in 0..8 {
            assert_eq!(persisted["enabledPlugins"][format!("plugin-{n}")], true);
        }
    }

    #[test]
    fn local_toggle_retains_inherited_enabled_plugins_in_runtime_view() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let mut context = plugin_management_context(temp.path(), &store);
        let inherited_path = temp.path().join(".poemrc.json");
        fs::write(&inherited_path, r#"{"enabledPlugins":{"global":true}}"#).unwrap();
        crate::settings_path::reload_context_after_settings_commit(&mut context).unwrap();
        let settings = crate::config::get_config_path_for_source(&context, None).unwrap();
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(&settings, r#"{"enabledPlugins":{"local":true}}"#).unwrap();
        write_plugin_enabled(&mut context, "other", false).unwrap();
        assert!(
            context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"global".into())
        );
        assert!(
            context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"local".into())
        );
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
        assert!(persisted["enabledPlugins"].get("global").is_none());
    }

    #[test]
    fn toggling_reloads_deleted_keys_instead_of_resurrecting_stale_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let mut context = plugin_management_context(temp.path(), &store);
        write_plugin_enabled(&mut context, "deleted", true).unwrap();
        let path = crate::config::get_config_path_for_source(&context, None).unwrap();
        fs::write(&path, r#"{"enabledPlugins":{}}"#).unwrap();
        write_plugin_enabled(&mut context, "other", true).unwrap();
        assert!(
            !context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"deleted".into())
        );
        assert!(
            context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"other".into())
        );
    }

    #[test]
    fn indexed_external_import_updates_and_removes_only_managed_copy() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let source = temp.path().join("external");
        write_plugin_source(&source, "example", "1.0.0", &[], Some("old"));
        let mut context = plugin_management_context(temp.path(), &store);
        fs::write(store.join("installed_plugins.json"), serde_json::json!({"plugins":{"example@official":[{"version":"1.0.0","installPath":source}]}}).to_string()).unwrap();
        render_plugin(&mut context, &["import".into(), "example@official".into()]).unwrap();
        let managed = crate::runtime::discover_plugins_for_runtime(&context).unwrap();
        assert_eq!(
            managed[0].root_dir,
            store.join("example@official").canonicalize().unwrap()
        );
        let update = temp.path().join("update");
        write_plugin_source(&update, "example", "2.0.0", &[], Some("new"));
        render_plugin(
            &mut context,
            &[
                "update".into(),
                "example@official".into(),
                update.display().to_string(),
            ],
        )
        .unwrap();
        assert_eq!(
            crate::runtime::discover_plugins_for_runtime(&context).unwrap()[0]
                .manifest
                .version,
            "2.0.0"
        );
        verify_plugin_source(
            &context,
            &crate::runtime::discover_plugins_for_runtime(&context).unwrap()[0],
        )
        .unwrap();
        render_plugin(&mut context, &["remove".into(), "example@official".into()]).unwrap();
        assert!(source.join("plugin.json").is_file());
        assert!(!store.join("example@official").exists());
        let remaining = crate::runtime::discover_plugins_for_runtime(&context).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].root_dir, source);
        assert!(
            !context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"example@official".into())
        );
    }

    #[test]
    fn snapshot_migration_reports_discovery_failures() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let mut context = plugin_management_context(temp.path(), &store);
        fs::create_dir_all(store.join("broken")).unwrap();
        fs::write(store.join("broken/plugin.json"), "invalid json").unwrap();
        context.runtime_config.project.enabled_plugins = vec!["broken".into()];
        let failures = migrate_enabled_plugin_snapshots(&context);
        assert!(!failures.is_empty());
        assert!(failures.iter().any(|failure| failure.contains("broken")));
    }

    #[test]
    fn enabling_indexed_manifest_pins_its_installed_catalog_version() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let mut context = plugin_management_context(temp.path(), &store);
        let package = temp.path().join("external-cache/example/1.0.0");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("README.md"), "LSP package").unwrap();
        let catalog = store.join("marketplaces/official/.claude-plugin");
        fs::create_dir_all(&catalog).unwrap();
        fs::write(catalog.join("marketplace.json"), r#"{"plugins":[{"name":"example","version":"1.0.0","strict":false,"lspServers":{"rust":{"command":"rust-analyzer","extensionToLanguage":{".rs":"rust"}}}}]}"#).unwrap();
        fs::write(store.join("installed_plugins.json"), serde_json::json!({"version":2,"plugins":{"example@official":[{"scope":"user","version":"1.0.0","installPath":package}]}}).to_string()).unwrap();
        // Migrate an already-enabled installation before its first use; no toggle required.
        context.runtime_config.project.enabled_plugins = vec!["example@official".into()];
        assert_eq!(
            crate::runtime::discover_plugins_for_runtime(&context)
                .unwrap()
                .len(),
            1
        );
        assert!(migrate_enabled_plugin_snapshots(&context).is_empty());
        assert!(
            store
                .join(".manifest-snapshots/example@official/1.0.0.json")
                .is_file()
        );
        render_plugin(&mut context, &["enable".into(), "example@official".into()]).unwrap();
        fs::write(
            catalog.join("marketplace.json"),
            r#"{"plugins":[{"name":"example","version":"2.0.0","strict":false}]}"#,
        )
        .unwrap();
        let plugins = crate::runtime::discover_plugins_for_runtime(&context).unwrap();
        let plugin = plugins
            .iter()
            .find(|plugin| plugin.manifest.id == "example@official")
            .unwrap();
        assert_eq!(plugin.manifest.version, "1.0.0");
        assert!(plugin.manifest.lsp_servers.is_some());
    }

    #[test]
    fn failed_enable_during_damaged_repair_restores_original_directory() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let source = temp.path().join("source");
        let mut context = plugin_management_context(temp.path(), &store);
        write_plugin_source(&source, "example", "1.0.0", &[], Some("new"));
        let damaged = store.join("example");
        fs::create_dir_all(&damaged).unwrap();
        fs::write(damaged.join("plugin.json"), "invalid json").unwrap();
        fs::write(damaged.join("original.txt"), "keep me").unwrap();
        let settings = crate::config::get_config_path_for_source(&context, None).unwrap();
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        // 隔离的上下文已经预建了空的 settings.json；把它换成同名目录，制造“写入配置失败”。
        let _ = fs::remove_file(&settings);
        fs::create_dir(&settings).unwrap();
        assert!(
            render_plugin(
                &mut context,
                &["install".into(), source.display().to_string()]
            )
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(damaged.join("original.txt")).unwrap(),
            "keep me"
        );
        assert_eq!(
            fs::read_to_string(damaged.join("plugin.json")).unwrap(),
            "invalid json"
        );
    }

    #[test]
    fn plugin_transaction_respects_os_store_lock() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("installed");
        let mut context = plugin_management_context(temp.path(), &store);
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(store.join(".plugin-store.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let error = render_plugin(&mut context, &["enable".into(), "missing".into()]).unwrap_err();
        assert!(error.to_string().contains("transaction is active"));
    }

    #[test]
    fn plugin_list_uses_discovery_instead_of_context_snapshot() {
        let context = CliContext::snapshot();
        let output = render_plugin_list(&context).unwrap();
        assert!(output.contains("plugins:"));
        assert!(output.contains("discovered="));
        assert!(!output.contains("core-tools"));
    }

    #[test]
    fn plugin_list_empty_is_explicit() {
        let context = CliContext::snapshot();
        let output = render_plugin_list(&context).unwrap();
        assert!(output.contains("plugin: <empty>") || output.contains("plugin: "));
    }

    #[test]
    fn plugin_details_uses_real_discovery() {
        let context = CliContext::snapshot();
        let output = render_plugin_details(&context).unwrap();
        assert!(output.contains("discovered="));
    }

    #[test]
    fn plugin_status_labels() {
        assert_eq!(PluginStatus::Active.label(), "active");
        assert_eq!(PluginStatus::Disabled.label(), "disabled");
        assert_eq!(PluginStatus::Error.label(), "error");
    }

    #[test]
    fn validate_plugins_ok() {
        let plugins = vec!["core-tools".to_string()];
        let errors = validate_plugins(&plugins);
        assert!(errors.is_empty());
    }

    #[test]
    fn validate_plugins_catches_empty() {
        let plugins = vec!["".to_string()];
        let errors = validate_plugins(&plugins);
        assert!(!errors.is_empty());
    }

    #[test]
    fn plugin_enable_and_disable_persist_and_update_runtime_state() {
        let root = std::env::temp_dir().join(format!(
            "poem-plugin-management-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let plugin_root = root.join(".poem").join("plugins").join("demo");
        fs::create_dir_all(&plugin_root).unwrap();
        fs::write(
            plugin_root.join("plugin.json"),
            r#"{"id":"demo-plugin","version":"1.0.0","entry":"index.js","permissions":[]}"#,
        )
        .unwrap();
        fs::write(plugin_root.join("index.js"), "// fixture entry").unwrap();
        let config_path = root.join(".poemrc.json");
        fs::write(&config_path, r#"{"language":"zh-CN"}"#).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(&root);
        let mut project = ProjectConfig::default();
        project.language = "zh-CN".to_string();
        context.runtime_config = isolated_runtime_config(&root, project, vec![config_path.clone()]);

        let enabled = render_plugin(
            &mut context,
            &["enable".to_string(), "demo-plugin".to_string()],
        )
        .unwrap();
        assert!(enabled.contains("status=active"));
        assert_eq!(
            context.runtime_config.project.enabled_plugins,
            vec!["demo-plugin"]
        );
        let persisted: Value = serde_json::from_str(
            &fs::read_to_string(crate::config::get_config_path_for_source(&context, None).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["enabledPlugins"]["demo-plugin"], true);

        let disabled = render_plugin(
            &mut context,
            &["disable".to_string(), "demo-plugin".to_string()],
        )
        .unwrap();
        assert!(disabled.contains("status=disabled"));
        assert!(context.runtime_config.project.enabled_plugins.is_empty());
        let persisted: Value = serde_json::from_str(
            &fs::read_to_string(crate::config::get_config_path_for_source(&context, None).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["enabledPlugins"]["demo-plugin"], false);
        fs::remove_file(plugin_root.join("index.js")).unwrap();
        assert!(render_plugin(&mut context, &["enable".into(), "demo-plugin".into()]).is_err());
        assert!(context.runtime_config.project.enabled_plugins.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn local_pvix_install_update_and_damaged_repair_preserve_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let store = temp.path().join("installed");
        fs::create_dir_all(source.join("skills/local")).unwrap();
        fs::write(source.join("skills/local/SKILL.md"), "Local skill v1").unwrap();
        let manifest = poem_plugins::pvix::PvixManifest::new("local-skill", "1.0.0");
        fs::write(
            source.join("plugin.json"),
            r#"{"name":"local-skill","version":"1.0.0","skills":["./skills"]}"#,
        )
        .unwrap();
        let archive = temp.path().join("local.pvix");
        poem_plugins::pvix::pack_directory(&source, &archive, &manifest).unwrap();
        let mut context = plugin_management_context(temp.path(), &store);
        fs::create_dir_all(store.join("local-skill")).unwrap();
        fs::write(store.join("local-skill/README.md"), "damaged package").unwrap();
        render_plugin(
            &mut context,
            &["install".into(), archive.display().to_string()],
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(store.join("local-skill/skills/local/SKILL.md")).unwrap(),
            "Local skill v1"
        );
        assert!(
            fs::read_dir(store.join(".trash"))
                .unwrap()
                .filter_map(Result::ok)
                .any(|e| e.path().join("README.md").is_file())
        );
        fs::write(source.join("skills/local/SKILL.md"), "Local skill v2").unwrap();
        fs::write(
            source.join("plugin.json"),
            r#"{"name":"local-skill","version":"2.0.0","skills":["./skills"]}"#,
        )
        .unwrap();
        let archive2 = temp.path().join("update.pvix");
        poem_plugins::pvix::pack_directory(
            &source,
            &archive2,
            &poem_plugins::pvix::PvixManifest::new("local-skill", "2.0.0"),
        )
        .unwrap();
        render_plugin(
            &mut context,
            &[
                "update".into(),
                "local-skill".into(),
                archive2.display().to_string(),
            ],
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(store.join("local-skill/skills/local/SKILL.md")).unwrap(),
            "Local skill v2"
        );
    }

    #[test]
    fn plugin_install_copies_verifies_enables_and_is_discoverable() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let store = temp.path().join("installed");
        write_plugin_source(&source, "demo-plugin", "1.0.0", &[], Some("v1"));
        let mut context = plugin_management_context(temp.path(), &store);

        let output = render_plugin(
            &mut context,
            &["install".to_string(), source.display().to_string()],
        )
        .unwrap();

        assert!(output.contains("plugin: installed"));
        assert!(output.contains("sha256="));
        assert_eq!(
            fs::read_to_string(store.join("demo-plugin").join("index.js")).unwrap(),
            "v1"
        );
        assert_eq!(
            context.runtime_config.project.enabled_plugins,
            vec!["demo-plugin"]
        );
        let discovered = crate::runtime::discover_plugins_for_runtime(&context).unwrap();
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].manifest.id, "demo-plugin");
    }

    #[test]
    fn plugin_update_is_atomic_and_preserves_recovery_copy() {
        let temp = tempfile::tempdir().unwrap();
        let source_v1 = temp.path().join("source-v1");
        let source_v2 = temp.path().join("source-v2");
        let store = temp.path().join("installed");
        write_plugin_source(&source_v1, "demo-plugin", "1.0.0", &[], Some("v1"));
        write_plugin_source(&source_v2, "demo-plugin", "2.0.0", &[], Some("v2"));
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".to_string(), source_v1.display().to_string()],
        )
        .unwrap();

        let output = render_plugin(
            &mut context,
            &[
                "update".to_string(),
                "demo-plugin".to_string(),
                source_v2.display().to_string(),
            ],
        )
        .unwrap();

        assert!(output.contains("from_version=1.0.0"));
        assert!(output.contains("to_version=2.0.0"));
        assert_eq!(
            fs::read_to_string(store.join("demo-plugin").join("index.js")).unwrap(),
            "v2"
        );
        let recovery_entries = fs::read_dir(store.join(".trash"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(recovery_entries.len(), 1);
        assert_eq!(
            fs::read_to_string(recovery_entries[0].path().join("index.js")).unwrap(),
            "v1"
        );
    }

    #[test]
    fn invalid_update_leaves_installed_version_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let source_v1 = temp.path().join("source-v1");
        let broken_v2 = temp.path().join("broken-v2");
        let store = temp.path().join("installed");
        write_plugin_source(&source_v1, "demo-plugin", "1.0.0", &[], Some("v1"));
        write_plugin_source(&broken_v2, "demo-plugin", "2.0.0", &[], None);
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".to_string(), source_v1.display().to_string()],
        )
        .unwrap();

        assert!(
            render_plugin(
                &mut context,
                &[
                    "update".to_string(),
                    "demo-plugin".to_string(),
                    broken_v2.display().to_string(),
                ],
            )
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(store.join("demo-plugin").join("index.js")).unwrap(),
            "v1"
        );
        assert!(
            fs::read_dir(store.join(".trash"))
                .map(|entries| entries.count() == 0)
                .unwrap_or(true)
        );
    }

    #[test]
    fn plugin_remove_is_recoverable_and_disables_plugin() {
        // Every install/remove writes a timestamped settings backup into the shared test home;
        // hold the process-environment lock so these tests do not race on that file.
        let _serial = crate::test_env::lock();
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let store = temp.path().join("installed");
        write_plugin_source(&source, "demo-plugin", "1.0.0", &[], Some("v1"));
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".to_string(), source.display().to_string()],
        )
        .unwrap();

        let output = render_plugin(
            &mut context,
            &["remove".to_string(), "demo-plugin".to_string()],
        )
        .unwrap();

        assert!(output.contains("recoverable=true"));
        assert!(!store.join("demo-plugin").exists());
        assert!(context.runtime_config.project.enabled_plugins.is_empty());
        assert_eq!(
            fs::read_dir(store.join(".trash"))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .len(),
            1
        );
    }

    /// Installs `demo-plugin`, writes plugin data the way the plugin page does, and returns the
    /// pieces the data-lifecycle tests need. The data directory is redirected into `temp`.
    fn install_with_data(temp: &Path) -> (CliContext, PathBuf, PathBuf) {
        let source = temp.join("source");
        let store = temp.join("installed");
        write_plugin_source(&source, "demo-plugin", "1.0.0", &[], Some("v1"));
        let mut context = plugin_management_context(temp, &store);
        render_plugin(
            &mut context,
            &["install".to_string(), source.display().to_string()],
        )
        .unwrap();
        let mut values = serde_json::Map::new();
        values.insert("enabled".into(), serde_json::json!(true));
        values.insert("allowDesktopScope".into(), serde_json::json!(true));
        values.insert("isolation".into(), serde_json::json!("window"));
        poem_plugins::plugin_settings::write("demo-plugin", &values).unwrap();
        let data = poem_plugins::plugin_settings::data_dir("demo-plugin");
        fs::write(
            data.join("audit.jsonl"),
            "{}
",
        )
        .unwrap();
        (context, source, data)
    }

    #[test]
    fn plugin_remove_keeps_data_by_default_and_a_reinstall_finds_it_with_risky_switches_off() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set(
            "POEM_CODE_PLUGIN_CACHE_DIR",
            temp.path().join("cache"),
        );
        let (mut context, source, data) = install_with_data(temp.path());

        let removed = render_plugin(
            &mut context,
            &["remove".to_string(), "demo-plugin".to_string()],
        )
        .unwrap();
        assert!(removed.contains("plugin_data=kept"), "{removed}");
        assert!(
            data.join("settings.json").exists(),
            "data survives a default removal"
        );

        let reinstalled = render_plugin(
            &mut context,
            &["install".to_string(), source.display().to_string()],
        )
        .unwrap();
        assert!(
            reinstalled.contains("plugin_data=found_from_earlier_install"),
            "{reinstalled}"
        );
        assert!(
            reinstalled.contains("plugin_settings=restored"),
            "{reinstalled}"
        );
        assert!(
            reinstalled.contains("plugin_settings_reset_to_off=enabled,allowDesktopScope"),
            "{reinstalled}"
        );

        let settings = poem_plugins::plugin_settings::read("demo-plugin").unwrap();
        assert_eq!(
            settings["enabled"],
            serde_json::json!(false),
            "a reinstall never re-enables"
        );
        assert_eq!(settings["allowDesktopScope"], serde_json::json!(false));
        assert_eq!(
            settings["isolation"],
            serde_json::json!("window"),
            "safe preference is kept"
        );
        assert!(data.join("audit.jsonl").exists());
    }

    #[test]
    fn plugin_remove_with_purge_deletes_the_data_and_a_reinstall_starts_clean() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set(
            "POEM_CODE_PLUGIN_CACHE_DIR",
            temp.path().join("cache"),
        );
        let (mut context, source, data) = install_with_data(temp.path());

        let removed = render_plugin(
            &mut context,
            &[
                "remove".to_string(),
                "demo-plugin".to_string(),
                "--purge-data".to_string(),
            ],
        )
        .unwrap();
        assert!(removed.contains("plugin_data=purged"), "{removed}");
        assert!(removed.contains("plugin_data_bytes_removed="), "{removed}");
        assert!(!data.exists(), "purge removes the whole data directory");

        let reinstalled = render_plugin(
            &mut context,
            &["install".to_string(), source.display().to_string()],
        )
        .unwrap();
        assert!(!reinstalled.contains("plugin_data="), "{reinstalled}");
        assert!(
            poem_plugins::plugin_settings::read("demo-plugin")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn plugin_remove_with_explicit_keep_data_flag_matches_the_default() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set(
            "POEM_CODE_PLUGIN_CACHE_DIR",
            temp.path().join("cache"),
        );
        let (mut context, _source, data) = install_with_data(temp.path());
        let removed = render_plugin(
            &mut context,
            &[
                "remove".to_string(),
                "demo-plugin".to_string(),
                "--keep-data".to_string(),
            ],
        )
        .unwrap();
        assert!(removed.contains("plugin_data=kept"), "{removed}");
        assert!(data.exists());
    }

    #[test]
    fn plugin_remove_of_a_plugin_without_data_reports_none_for_either_choice() {
        for flag in [None, Some("--purge-data")] {
            let temp = tempfile::tempdir().unwrap();
            let _env = crate::test_env::EnvVarGuard::set(
                "POEM_CODE_PLUGIN_CACHE_DIR",
                temp.path().join("cache"),
            );
            let source = temp.path().join("source");
            let store = temp.path().join("installed");
            write_plugin_source(&source, "demo-plugin", "1.0.0", &[], Some("v1"));
            let mut context = plugin_management_context(temp.path(), &store);
            render_plugin(
                &mut context,
                &["install".to_string(), source.display().to_string()],
            )
            .unwrap();
            let mut args = vec!["remove".to_string(), "demo-plugin".to_string()];
            args.extend(flag.map(str::to_string));
            let removed = render_plugin(&mut context, &args).unwrap();
            assert!(removed.contains("plugin_data=none"), "{removed}");
        }
    }

    #[test]
    fn a_removal_that_is_refused_before_commit_never_deletes_the_data() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set(
            "POEM_CODE_PLUGIN_CACHE_DIR",
            temp.path().join("cache"),
        );
        let (mut context, _source, data) = install_with_data(temp.path());
        let store = temp.path().join("installed");

        // The authority check passes for the first calls, then refuses (permission revoked /
        // user cancelled while the removal was in flight). Try every cut-off point.
        for allowed in 0..8 {
            let calls = AtomicUsize::new(0);
            let outcome = render_plugin_remove_with_data_checked(
                &mut context,
                "demo-plugin",
                poem_plugins::plugin_settings::DataDisposition::Purge,
                || {
                    if calls.fetch_add(1, Ordering::SeqCst) >= allowed {
                        Err("cancelled".to_string())
                    } else {
                        Ok(())
                    }
                },
            );
            if outcome.is_ok() {
                break; // enough calls were allowed for the removal to finish; stop probing
            }
            assert!(
                data.join("settings.json").exists(),
                "data deleted although the removal failed (allowed checks: {allowed})"
            );
            assert!(
                store.join("demo-plugin").exists(),
                "plugin files must be restored (allowed: {allowed})"
            );
        }
    }

    #[test]
    fn a_completed_checked_removal_honours_the_choice_in_both_directions() {
        use poem_plugins::plugin_settings::DataDisposition::{Keep, Purge};
        for (choice, expect_marker, data_survives) in [
            (Keep, "plugin_data=kept", true),
            (Purge, "plugin_data=purged", false),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let _env = crate::test_env::EnvVarGuard::set(
                "POEM_CODE_PLUGIN_CACHE_DIR",
                temp.path().join("cache"),
            );
            let (mut context, _source, data) = install_with_data(temp.path());
            let out =
                render_plugin_remove_with_data_checked(&mut context, "demo-plugin", choice, || {
                    Ok(())
                })
                .unwrap();
            assert!(out.contains(expect_marker), "{choice:?}: {out}");
            assert_eq!(data.exists(), data_survives, "{choice:?}");
        }
    }

    #[test]
    fn plugin_remove_rejects_an_unknown_data_flag() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set(
            "POEM_CODE_PLUGIN_CACHE_DIR",
            temp.path().join("cache"),
        );
        let (mut context, _source, data) = install_with_data(temp.path());
        assert!(
            render_plugin(
                &mut context,
                &[
                    "remove".to_string(),
                    "demo-plugin".to_string(),
                    "--wipe-everything".to_string()
                ],
            )
            .is_err()
        );
        assert!(
            data.join("settings.json").exists(),
            "nothing is deleted on a bad flag"
        );
        assert!(
            context
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"demo-plugin".to_string())
        );
    }

    #[test]
    fn plugin_remove_blocks_installed_dependents() {
        let _serial = crate::test_env::lock();
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("base-source");
        let dependent = temp.path().join("dependent-source");
        let store = temp.path().join("installed");
        write_plugin_source(&base, "base", "1.0.0", &[], Some("base"));
        write_plugin_source(
            &dependent,
            "dependent",
            "1.0.0",
            &["base"],
            Some("dependent"),
        );
        let mut context = plugin_management_context(temp.path(), &store);
        render_plugin(
            &mut context,
            &["install".to_string(), base.display().to_string()],
        )
        .unwrap();
        render_plugin(
            &mut context,
            &["install".to_string(), dependent.display().to_string()],
        )
        .unwrap();

        let error =
            render_plugin(&mut context, &["remove".to_string(), "base".to_string()]).unwrap_err();
        assert!(error.to_string().contains("dependent"));
        assert!(store.join("base").is_dir());
    }

    #[test]
    fn plugin_install_rejects_manifest_path_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let store = temp.path().join("installed");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("plugin.json"),
            r#"{"id":"escape","version":"1.0.0","entry":"../outside.js","permissions":[]}"#,
        )
        .unwrap();
        fs::write(temp.path().join("outside.js"), "outside").unwrap();
        let mut context = plugin_management_context(temp.path(), &store);

        let error = render_plugin(
            &mut context,
            &["install".to_string(), source.display().to_string()],
        )
        .unwrap_err();

        assert!(error.to_string().contains("inside the plugin directory"));
        assert!(
            crate::runtime::discover_plugins_for_runtime(&context)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn plugin_file_mutations_respect_write_policy() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let store = temp.path().join("installed");
        write_plugin_source(&source, "demo-plugin", "1.0.0", &[], Some("v1"));
        let mut context = plugin_management_context(temp.path(), &store);
        context.allow_write = false;

        assert_eq!(
            render_plugin(
                &mut context,
                &["install".to_string(), source.display().to_string()],
            )
            .unwrap_err(),
            CliError::PermissionDenied
        );
        assert!(
            crate::runtime::discover_plugins_for_runtime(&context)
                .unwrap()
                .is_empty()
        );
    }
}

fn archive_digest(path: &Path) -> Result<String, CliError> {
    let mut file = File::open(path).map_err(|e| file_error(path, "read owned archive", e))?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let size = file
            .read(&mut buffer)
            .map_err(|e| file_error(path, "hash owned archive", e))?;
        if size == 0 {
            break;
        }
        total += size as u64;
        if total > MAX_PLUGIN_BYTES {
            return Err(plugin_load_error(
                "<archive>",
                "Archive exceeds budget".into(),
            ));
        }
        digest.update(&buffer[..size]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn write_install_receipt(
    staging: &Path,
    plugin: &DiscoveredPlugin,
    fingerprint: &str,
    origin: Option<poem_plugins::install_receipt::Source>,
    verified: Option<&VerifiedMarketplaceCommit<'_>>,
) -> Result<(), CliError> {
    let result = (|| {
        let source = if let Some(binding) = verified {
            let staged =
                PluginDiscovery::discover_plugin_dir(staging).map_err(|e| e.to_string())?;
            if staged.manifest != binding.prepared.manifest
                || staged.manifest.id != plugin.manifest.id
                || staged.manifest.version != plugin.manifest.version
                || fingerprint != binding.fingerprint
                || plugin_content_fingerprint(staging).map_err(|e| e.to_string())?
                    != binding.fingerprint
            {
                return Err(
                    "Actual staged marketplace content differs from the verified archive".into(),
                );
            }
            binding.check()?
        } else {
            match origin {
                Some(source) => source,
                None => poem_plugins::install_receipt::Source::directory(&plugin.root_dir)?,
            }
        };
        poem_plugins::install_receipt::write(
            staging,
            &plugin.manifest.id,
            &plugin.manifest.version,
            fingerprint,
            source,
        )
    })();
    if let Err(reason) = result {
        cleanup_staging(staging);
        return Err(plugin_load_error(&plugin.manifest.id, reason));
    }
    Ok(())
}
/// Read-only provenance diagnosis. Missing receipts are legacy/unmanaged, never verified.
pub fn inspect_plugin_provenance(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
) -> Result<Value, CliError> {
    if !host_receipt_root(context, plugin)? {
        return Ok(
            serde_json::json!({"pluginId":plugin.manifest.id,"receipt":null,"status":"unverified_external","osTamperProof":false}),
        );
    }
    let fingerprint = plugin_content_fingerprint(&plugin.root_dir)?;
    poem_plugins::install_receipt::verify(&plugin.root_dir,&plugin.manifest.id,&plugin.manifest.version,&fingerprint)
        .map(|receipt|serde_json::json!({"pluginId":plugin.manifest.id,"contentSha256":fingerprint,"receipt":receipt,"osTamperProof":false}))
        .map_err(|reason|plugin_load_error(&plugin.manifest.id,reason))
}

/// Missing receipts remain explicitly unverified legacy/external sources.
/// A present receipt must match both current content and current revocation policy.
pub fn verify_plugin_source(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
) -> Result<(), CliError> {
    if !host_receipt_root(context, plugin)? {
        return Ok(());
    }
    if poem_plugins::install_receipt::read(&plugin.root_dir)
        .map_err(|reason| plugin_load_error(&plugin.manifest.id, reason))?
        .is_none()
    {
        return Ok(());
    }
    let content = plugin_content_fingerprint(&plugin.root_dir)?;
    poem_plugins::install_receipt::verify(
        &plugin.root_dir,
        &plugin.manifest.id,
        &plugin.manifest.version,
        &content,
    )
    .map(|_| ())
    .map_err(|reason| plugin_load_error(&plugin.manifest.id, reason))
}

pub(crate) fn host_receipt_root(
    context: &CliContext,
    plugin: &DiscoveredPlugin,
) -> Result<bool, CliError> {
    let path = fs::canonicalize(&plugin.root_dir)
        .map_err(|error| file_error(&plugin.root_dir, "resolve receipt owner", error))?;
    let roots = [
        crate::runtime::plugin_directory_for_runtime(context),
        PluginDiscovery::with_default_path()
            .plugins_dir()
            .to_path_buf(),
    ];
    Ok(roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .any(|root| path.parent() == Some(root.as_path())))
}

#[cfg(test)]
mod fingerprint_cache_tests {
    use super::*;

    fn age(path: &Path) {
        // Make the file look old enough that its signature is cacheable.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    fn package() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("bin")).unwrap();
        fs::write(dir.path().join("plugin.json"), b"{\"a\":1}").unwrap();
        fs::write(dir.path().join("bin/tool.exe"), vec![7u8; 4096]).unwrap();
        age(&dir.path().join("plugin.json"));
        age(&dir.path().join("bin/tool.exe"));
        dir
    }

    #[test]
    fn the_fingerprint_matches_the_uncached_hash_and_is_stable() {
        let dir = package();
        let direct = fingerprint_tree(dir.path()).unwrap();
        assert_eq!(plugin_content_fingerprint(dir.path()).unwrap(), direct);
        assert_eq!(
            plugin_content_fingerprint(dir.path()).unwrap(),
            direct,
            "second call served from cache"
        );
    }

    #[test]
    fn a_same_size_edit_is_noticed_once_the_modified_time_moves() {
        let dir = package();
        let before = plugin_content_fingerprint(dir.path()).unwrap();
        let file = dir.path().join("bin/tool.exe");
        fs::write(&file, vec![9u8; 4096]).unwrap();
        age(&file);
        // Same size, different bytes; the modified time is set to an hour ago, which differs from
        // the cached value only by sub-second precision, so also move it clearly.
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
            .unwrap();
        let after = plugin_content_fingerprint(dir.path()).unwrap();
        assert_ne!(before, after);
        assert_eq!(after, fingerprint_tree(dir.path()).unwrap());
    }

    #[test]
    fn adding_or_removing_a_file_changes_the_fingerprint() {
        let dir = package();
        let before = plugin_content_fingerprint(dir.path()).unwrap();
        fs::write(dir.path().join("extra.txt"), b"x").unwrap();
        age(&dir.path().join("extra.txt"));
        let with_extra = plugin_content_fingerprint(dir.path()).unwrap();
        assert_ne!(before, with_extra);
        fs::remove_file(dir.path().join("extra.txt")).unwrap();
        assert_eq!(plugin_content_fingerprint(dir.path()).unwrap(), before);
    }

    #[test]
    fn a_just_modified_file_is_never_served_from_cache() {
        let dir = package();
        let file = dir.path().join("plugin.json");
        fs::write(&file, b"{\"a\":2}").unwrap(); // modified now: inside the two-second window
        let first = plugin_content_fingerprint(dir.path()).unwrap();
        fs::write(&file, b"{\"a\":3}").unwrap(); // same size, same second
        let second = plugin_content_fingerprint(dir.path()).unwrap();
        assert_ne!(first, second, "a fresh signature must not be trusted");
    }

    #[test]
    fn a_missing_directory_is_an_error_not_a_cached_value() {
        let dir = tempfile::tempdir().unwrap();
        assert!(plugin_content_fingerprint(&dir.path().join("nope")).is_err());
    }
}
