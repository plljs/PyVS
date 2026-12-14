//! Bounded marketplace dependency preparation. Only owned, verified archives
//! enter the shared whole-plan publisher; discovery never starts plugin code.
use super::*;
use poem_plugins::dependency_plan::{CandidateInput, InstalledCandidateInput, PlanInput};
use std::collections::{BTreeSet, VecDeque};
use tempfile::{NamedTempFile, TempDir};

struct Artifact {
    manifest: serde_json::Value,
    id: String,
    info: MarketplaceDownloadInfo,
    archive: NamedTempFile,
    proof: poem_plugins::artifact_verification::VerifiedArtifact,
}
pub(super) struct PreparedGroup {
    input: serde_json::Value,
    root_id: String,
    root_version: String,
    updated: bool,
    artifacts: Vec<Artifact>,
    directory: TempDir,
}

fn cancelled(lease: &transfers::Lease) -> Result<(), String> {
    if lease.control.is_cancelled() {
        Err("Marketplace installation cancelled".into())
    } else {
        Ok(())
    }
}
fn add_requirements(
    manifest: &poem_plugins::PluginManifest,
    ranges: &mut BTreeMap<String, BTreeSet<String>>,
    queue: &mut VecDeque<String>,
) -> Result<(), String> {
    manifest.validate().map_err(|e| e.to_string())?;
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
        poem_plugins::manifest::dependency_version_matches("0.0.0", range)
            .map_err(|e| e.to_string())?;
        if ranges
            .entry(dependency.clone())
            .or_default()
            .insert(range.into())
        {
            queue.push_back(dependency.clone());
        }
    }
    if ranges.len() > 64 {
        return Err("Marketplace dependency discovery exceeds 64 identities".into());
    }
    Ok(())
}
fn compatible_installed<'a>(
    request: &str,
    ranges: &BTreeSet<String>,
    installed: &'a [InstalledCandidateInput],
) -> Result<Option<poem_plugins::PluginManifest>, String> {
    let matches = installed
        .iter()
        .map(|item| poem_plugins::dependency_plan::manifest_from_plan_value(&item.manifest))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|manifest| poem_plugins::dependency_graph::matches_id(&manifest.id, request))
        .collect::<Vec<_>>();
    if matches.len() > 1 {
        return Err(format!(
            "Installed dependency {request} is ambiguous; qualify its identity"
        ));
    }
    Ok(matches.into_iter().next().filter(|manifest| {
        ranges.iter().all(|range| {
            poem_plugins::manifest::dependency_version_matches(&manifest.version, range)
                .unwrap_or(false)
        })
    }))
}
fn any_range(version: &str, ranges: &BTreeSet<String>) -> bool {
    ranges.iter().any(|range| {
        poem_plugins::manifest::dependency_version_matches(version, range).unwrap_or(false)
    })
}
async fn detail(
    client: &Client,
    base: &Url,
    id: &str,
    request: &MarketplaceDownloadRequest,
) -> Result<Option<MarketplacePluginDetail>, String> {
    let mut url = plugin_endpoint(base, id)?;
    append_optional_query(&mut url, "platform", request.platform.as_deref());
    append_optional_query(&mut url, "arch", request.arch.as_deref());
    append_optional_query(&mut url, "app_version", request.app_version.as_deref());
    url.query_pairs_mut().append_pair(
        "include_prerelease",
        if request.include_prerelease.unwrap_or(false) {
            "true"
        } else {
            "false"
        },
    );
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Marketplace dependency detail request failed: {e}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode_api_response(response).await.map(Some)
}
async fn versions(
    client: &Client,
    base: &Url,
    id: &str,
) -> Result<Vec<MarketplacePluginVersion>, String> {
    let mut url = plugin_endpoint(base, id)?;
    url.path_segments_mut()
        .map_err(|_| "Invalid marketplace base URL")?
        .push("versions");
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Marketplace dependency versions request failed: {e}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let values: Vec<MarketplacePluginVersion> = decode_api_response(response).await?;
    if values.len() > 256 {
        return Err("Marketplace versions exceed the 256-candidate planning budget".into());
    }
    Ok(values)
}

async fn download(
    client: &Client,
    base: &Url,
    detail: &MarketplacePluginDetail,
    request: &MarketplaceDownloadRequest,
    directory: &Path,
    lease: &transfers::Lease,
    policy: &Path,
    configured_public_key: Option<&str>,
    total: &mut u64,
) -> Result<Option<Artifact>, String> {
    cancelled(lease)?;
    let endpoint_id = if detail.slug.is_empty() {
        &detail.id
    } else {
        &detail.slug
    };
    let mut endpoint = plugin_endpoint(base, endpoint_id)?;
    endpoint
        .path_segments_mut()
        .map_err(|_| "Invalid marketplace base URL")?
        .push("download");
    let response = client
        .post(endpoint)
        .json(request)
        .send()
        .await
        .map_err(|e| format!("Marketplace download metadata request failed: {e}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let info: MarketplaceDownloadInfo = decode_api_response(response).await?;
    if info.plugin_id != detail.id && info.plugin_id != detail.slug {
        return Err("Marketplace download metadata refers to another plugin".into());
    }
    if request
        .version
        .as_deref()
        .is_some_and(|version| version != info.version)
    {
        return Err("Marketplace download returned another requested version".into());
    }
    let remaining = (MAX_PLUGIN_PACKAGE_BYTES as u64)
        .checked_sub(*total)
        .ok_or("Marketplace dependency download budget exhausted")?;
    if remaining == 0 {
        return Err("Marketplace dependency archives exceed the cumulative 512 MiB budget".into());
    }
    let response = client
        .get(resolve_download_url(base, &info.download_url)?)
        .send()
        .await
        .map_err(|e| format!("Marketplace package download failed: {e}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let archive =
        transfers::stage_response(response, directory, remaining, info.size, &lease.control)
            .await?;
    let size = archive
        .as_file()
        .metadata()
        .map_err(|e| e.to_string())?
        .len();
    *total = total
        .checked_add(size)
        .filter(|value| *value <= MAX_PLUGIN_PACKAGE_BYTES as u64)
        .ok_or("Marketplace archives exceed cumulative 512 MiB")?;
    let bytes = std::fs::read(archive.path()).map_err(|e| e.to_string())?;
    let initial = verify_package_integrity(
        &bytes,
        &info,
        endpoint_id,
        base.as_str(),
        policy,
        configured_public_key,
    )?;
    let payload = tempfile::tempdir_in(directory).map_err(|e| e.to_string())?;
    let root =
        poem_plugins::artifact_verification::extract_marketplace_archive(&bytes, payload.path())?;
    let plugin =
        poem_plugins::PluginDiscovery::discover_plugin_dir(&root).map_err(|e| e.to_string())?;
    if plugin.manifest.id != detail.id && plugin.manifest.id != detail.slug {
        return Err(
            "Downloaded dependency manifest identity differs from marketplace metadata".into(),
        );
    }
    if plugin.manifest.version != info.version {
        return Err(
            "Downloaded dependency manifest version differs from signed download metadata".into(),
        );
    }
    poem_plugins::service::validate_package_assets(&plugin).map_err(|e| e.to_string())?;
    let proof = if plugin.manifest.id == *endpoint_id {
        initial
    } else {
        verify_package_integrity(
            &bytes,
            &info,
            &plugin.manifest.id,
            base.as_str(),
            policy,
            configured_public_key,
        )?
    };
    proof.recheck(
        &bytes,
        &plugin.manifest.id,
        &plugin.manifest.version,
        base.as_str(),
        policy,
    )?;
    let manifest = poem_plugins::dependency_plan::manifest_value_for_plan(&plugin)?;
    Ok(Some(Artifact {
        manifest,
        id: plugin.manifest.id,
        info,
        archive,
        proof,
    }))
}

/// Explicit base/context/policy inputs keep HTTP preparation independently
/// testable. The GUI state is consulted only at the final publication boundary.
pub(super) async fn prepare_group(
    client: &Client,
    base: &Url,
    context: &poem_cli::CliContext,
    plugin_id: &str,
    request: &MarketplaceDownloadRequest,
    lease: &transfers::Lease,
    policy: &Path,
    configured_public_key: Option<&str>,
) -> Result<PreparedGroup, String> {
    cancelled(lease)?;
    let installed =
        poem_cli::plugin::plugin_plan_installed_candidates(context).map_err(|e| e.to_string())?;
    let directory = tempfile::tempdir().map_err(|e| e.to_string())?;
    // 用户可在设置里提供市场发布者公钥；指纹与包声明一致时会自动 pin 进 source policy。
    let root_detail = detail(&client, base, plugin_id, request)
        .await?
        .ok_or("Requested marketplace plugin was not found")?;
    let mut total = 0u64;
    // The root is always an explicit real download candidate, even when a copy
    // with the same version is already installed.
    let root = download(
        &client,
        base,
        &root_detail,
        request,
        directory.path(),
        lease,
        policy,
        configured_public_key,
        &mut total,
    )
    .await?
    .ok_or("Requested marketplace plugin version was not found")?;
    poem_plugins::dependency_plan::manifest_from_plan_value(&root.manifest)?
        .validate_host_compatibility(poem_cli::plugin::plugin_host_version())
        .map_err(|e| e.to_string())?;
    let root_id = root.id.clone();
    let root_version = root.info.version.clone();
    let updated = installed.iter().any(|item| {
        poem_plugins::dependency_plan::manifest_from_plan_value(&item.manifest)
            .is_ok_and(|manifest| manifest.id == root_id)
    });
    let mut ranges = BTreeMap::new();
    let mut queue = VecDeque::new();
    add_requirements(
        &poem_plugins::dependency_plan::manifest_from_plan_value(&root.manifest)?,
        &mut ranges,
        &mut queue,
    )?;
    let mut artifacts = vec![root];
    let mut attempted = BTreeSet::new();
    let mut details = BTreeMap::new();
    let mut version_lists = BTreeMap::new();
    let mut processed = BTreeMap::new();
    let mut requested_identities = BTreeSet::from([root_id.clone()]);
    let mut skipped_installed = BTreeSet::new();
    let mut expand_installed = false;
    let plan = loop {
        while let Some(dependency) = queue.pop_front() {
            cancelled(lease)?;
            if ranges
                .keys()
                .filter(|request| !poem_plugins::dependency_graph::matches_id(&root_id, request))
                .count()
                + 1
                > 64
            {
                return Err(
                    "Marketplace dependency discovery exceeds 64 identities including the root"
                        .into(),
                );
            }
            let requirements = ranges[&dependency].clone();
            if processed.get(&dependency) == Some(&requirements) {
                continue;
            }
            processed.insert(dependency.clone(), requirements.clone());
            // Self/cyclic references are left to the shared solver, never fetched
            // repeatedly under alternate request spellings.
            if poem_plugins::dependency_graph::matches_id(&root_id, &dependency) {
                continue;
            }
            if let Some(manifest) = compatible_installed(&dependency, &requirements, &installed)? {
                add_requirements(&manifest, &mut ranges, &mut queue)?;
                if !expand_installed {
                    skipped_installed.insert(dependency.clone());
                    continue;
                }
            }
            if requested_identities.insert(dependency.clone()) && requested_identities.len() > 64 {
                return Err("Marketplace dependency discovery exceeds 64 identities".into());
            }
            if !details.contains_key(&dependency) {
                details.insert(
                    dependency.clone(),
                    detail(&client, base, &dependency, request).await?,
                );
            }
            let Some(info) = details[&dependency].as_ref() else {
                continue;
            };
            if !version_lists.contains_key(&dependency) {
                version_lists.insert(
                    dependency.clone(),
                    versions(
                        &client,
                        base,
                        if info.slug.is_empty() {
                            &info.id
                        } else {
                            &info.slug
                        },
                    )
                    .await?,
                );
            }
            let choices = version_lists[&dependency].clone();
            for version in choices {
                if !any_range(&version.version, &requirements)
                    || version.prerelease && !request.include_prerelease.unwrap_or(false)
                {
                    continue;
                }
                if !version.plugin_id.is_empty()
                    && version.plugin_id != info.id
                    && version.plugin_id != info.slug
                {
                    return Err("Marketplace version list contains another plugin identity".into());
                }
                // The download endpoint receives exact platform/arch and selects
                // its artifact. Version-list wildcard spellings are not a declared
                // API contract here and must not silently eliminate valid choices.
                if !attempted.insert((dependency.clone(), version.version.clone())) {
                    continue;
                }
                if attempted.len() >= 256 || artifacts.len() >= 256 {
                    return Err("Marketplace dependency candidates exceed 256".into());
                }
                let mut exact = request.clone();
                exact.version = Some(version.version);
                let Some(artifact) = download(
                    &client,
                    base,
                    info,
                    &exact,
                    directory.path(),
                    lease,
                    policy,
                    configured_public_key,
                    &mut total,
                )
                .await?
                else {
                    continue;
                };
                if !poem_plugins::dependency_graph::matches_id(&artifact.id, &dependency) {
                    return Err(format!(
                        "Downloaded package does not provide dependency {dependency}"
                    ));
                }
                let actual =
                    poem_plugins::dependency_plan::manifest_from_plan_value(&artifact.manifest)?;
                if actual
                    .validate_host_compatibility(poem_cli::plugin::plugin_host_version())
                    .is_err()
                {
                    continue;
                }
                if artifacts
                    .iter()
                    .any(|old| old.id == artifact.id && old.info.version == artifact.info.version)
                {
                    continue;
                }
                add_requirements(
                    &poem_plugins::dependency_plan::manifest_from_plan_value(&artifact.manifest)?,
                    &mut ranges,
                    &mut queue,
                )?;
                artifacts.push(artifact);
            }
        }
        let candidates = artifacts
            .iter()
            .map(|artifact| CandidateInput {
                manifest: artifact.manifest.clone(),
                source: base.as_str().into(),
                sha256: artifact.info.sha256.trim().to_ascii_lowercase(),
            })
            .collect();
        match poem_plugins::dependency_plan::plan_with_installed(
            PlanInput {
                roots: BTreeMap::from([(root_id.clone(), format!("={root_version}"))]),
                candidates,
            },
            installed.clone(),
            poem_cli::plugin::plugin_host_version(),
        ) {
            Ok(plan) => break plan,
            Err(_) if !expand_installed && !skipped_installed.is_empty() => {
                // A direct range can fit an installed package whose transitive
                // requirements conflict with another branch. Expand those skipped
                // identities only after the zero-download retained solve fails.
                expand_installed = true;
                processed.clear();
                queue.extend(skipped_installed.iter().cloned());
            }
            Err(error) => return Err(error),
        }
    };
    let mut prepared = Vec::new();
    for locked in &plan.packages {
        let artifact = artifacts
            .iter()
            .find(|artifact| {
                artifact.id == locked.id
                    && artifact.info.version == locked.version
                    && artifact.info.sha256.trim().to_ascii_lowercase() == locked.sha256
            })
            .ok_or("Selected dependency archive is missing")?;
        let bytes = std::fs::read(artifact.archive.path()).map_err(|e| e.to_string())?;
        artifact
            .proof
            .recheck(&bytes, &locked.id, &locked.version, base.as_str(), policy)?;
        prepared.push(serde_json::json!({"source":{"kind":"marketplace_archive","path":artifact.archive.path(),"source_url":base.as_str(),
            "signature":artifact.info.signature,"signing_key_id":artifact.info.signing_key_id,"signature_algorithm":artifact.info.signature_algorithm}}));
    }
    cancelled(lease)?;
    Ok(PreparedGroup {
        input: serde_json::json!({"plan":plan,"prepared":prepared}),
        root_id,
        root_version,
        updated,
        artifacts,
        directory,
    })
}

pub(super) async fn install(
    plugin_id: String,
    mut request: MarketplaceDownloadRequest,
    state: State<'_, GuiState>,
    lease: &transfers::Lease,
    allow_downgrade: bool,
    expected_workspace: Option<String>,
    expected_marketplace_url: Option<String>,
    expected_public_key_fingerprints: Option<Vec<String>>,
) -> Result<MarketplaceInstallResult, String> {
    let config = super::super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let public_key = effective_public_key();
    let key_fingerprints = marketplace_key_fingerprints(public_key.as_deref())?;
    if allow_downgrade && expected_public_key_fingerprints.as_ref() != Some(&key_fingerprints) {
        return Err(
            "Marketplace signing keys changed; reopen the marketplace before downgrading".into(),
        );
    }
    validate_install_origin(
        &config.working_directory,
        expected_workspace.as_deref(),
        request.version.as_deref(),
        allow_downgrade,
    )?;
    if allow_downgrade && expected_marketplace_url.is_none() {
        return Err("Version replacement requires the originating marketplace URL".into());
    }
    if let Some(expected) = expected_marketplace_url {
        if normalize_plugins_endpoint(&expected)? != base {
            return Err(
                "Marketplace source changed; reopen the marketplace before retrying".into(),
            );
        }
    }
    request.platform.get_or_insert_with(current_platform);
    request.arch.get_or_insert_with(current_arch);
    request
        .app_version
        .get_or_insert_with(|| poem_cli::plugin::plugin_host_version().to_string());
    request.include_prerelease.get_or_insert(false);
    let mut context = super::super::config::cli_context_for_app_config(&config)?;
    context.mcp_runtime = state.runtime.mcp_runtime_for_context(&context)?;
    let policy = poem_plugins::source_policy::default_path();
    let client = marketplace_client()?;
    let group = prepare_group(
        &client,
        &base,
        &context,
        &plugin_id,
        &request,
        lease,
        &policy,
        public_key.as_deref(),
    )
    .await?;
    let current = super::super::config::active_config(&state)?;
    let current_public_key = effective_public_key();
    if current.working_directory != config.working_directory
        || configured_base_url(&current)? != base
        || marketplace_key_fingerprints(current_public_key.as_deref())? != key_fingerprints
    {
        return Err("Active workspace or marketplace configuration changed during dependency preparation; try again".into());
    }
    let path = group.directory.path().join("apply-plan.json");
    std::fs::write(&path, group.input.to_string()).map_err(|e| e.to_string())?;
    cancelled(lease)?;
    lease.begin_commit()?;
    let result:Result<MarketplaceInstallResult,String>=tauri::async_runtime::spawn_blocking(move || {
        let mut args=vec!["apply-plan".into(),path.display().to_string()];
        if allow_downgrade { args.push("--allow-downgrade".into()); }
        let message=poem_cli::plugin::render_plugin(&mut context,&args).map_err(|e|e.to_string())?;
        let enabled=context.runtime_config.project.enabled_plugins.iter().any(|id|id==&group.root_id);
        // Own the temporary directory and every signed archive through commit.
        let _keep_preparation=(&group.directory,&group.artifacts);
        Ok(MarketplaceInstallResult{plugin_id:group.root_id,version:group.root_version,updated:group.updated,enabled,message})
    }).await.map_err(|error|format!("Plugin publication worker failed; inspect store recovery state before retrying: {error}"))?;
    if let Ok(installed) = &result {
        report_install_in_background(
            &base,
            &installed.plugin_id,
            &installed.version,
            request.platform.as_deref().unwrap_or_default(),
            request.arch.as_deref().unwrap_or_default(),
        );
    }
    result
}

/// 环境变量 `POEM_PLUGIN_MARKETPLACE_REPORT_INSTALLS` 为 `0`/`false`/`off`（不区分大小写）时关闭安装回报。
fn installs_reporting_enabled(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off")
    )
}

/// 匿名设备标识文件：`<本地数据目录>/poem/plugin-marketplace/device-id`。
/// 内容只是首次生成的随机数，不含任何硬件或用户信息。
fn device_id_path() -> Option<std::path::PathBuf> {
    dirs::data_local_dir().map(|d| d.join("poem").join("plugin-marketplace").join("device-id"))
}

fn load_or_create_device_id(path: &Path) -> Option<String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let existing = existing.trim();
        if existing.len() == 64 && existing.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(existing.to_string());
        }
    }
    let fresh = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(path, &fresh).ok()?;
    Some(fresh)
}

/// 只上报“盐 + 市场来源 + 随机设备 ID”的 SHA-256；原始设备 ID 不出本机，
/// 且同一设备对不同市场的哈希不同，无法跨市场关联。
fn hashed_device_id(device_id: &str, base: &Url) -> String {
    use sha2::{Digest, Sha256};
    let origin = base.origin().ascii_serialization();
    let mut hasher = Sha256::new();
    hasher.update(b"poem-plugin-marketplace-device-v1|");
    hasher.update(origin.as_bytes());
    hasher.update(b"|");
    hasher.update(device_id.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn install_report_request(
    base: &Url,
    plugin_id: &str,
    version: &str,
    platform: &str,
    arch: &str,
    enabled_env: Option<&str>,
    device_path: Option<&Path>,
) -> Option<(Url, serde_json::Value)> {
    if !installs_reporting_enabled(enabled_env) {
        return None;
    }
    let mut url = plugin_endpoint(base, plugin_id).ok()?;
    url.path_segments_mut().ok()?.push("installed");
    let mut body = serde_json::json!({"version": version, "platform": platform, "arch": arch});
    if let Some(id) = device_path.and_then(load_or_create_device_id) {
        body["device"] = serde_json::Value::String(hashed_device_id(&id, base));
    }
    Some((url, body))
}

/// 尽力而为地向市场回报一次安装（`POST <base>/<plugin_id>/installed`）。
/// 后台执行、不 await；任何错误都被忽略，不影响安装结果。请求体只含版本、平台信息与加盐哈希后的匿名设备标识。
fn report_install_in_background(
    base: &Url,
    plugin_id: &str,
    version: &str,
    platform: &str,
    arch: &str,
) {
    let env = std::env::var("POEM_PLUGIN_MARKETPLACE_REPORT_INSTALLS").ok();
    let Some((url, body)) = install_report_request(
        base,
        plugin_id,
        version,
        platform,
        arch,
        env.as_deref(),
        device_id_path().as_deref(),
    ) else {
        return;
    };
    let Ok(client) = marketplace_client() else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        // Failures (network, non-2xx, timeout) are intentionally ignored: reporting is best-effort.
        let _ = client
            .post(url)
            .timeout(Duration::from_secs(5))
            .json(&body)
            .send()
            .await;
    });
}

fn validate_install_origin(
    actual: &str,
    expected: Option<&str>,
    version: Option<&str>,
    allow_downgrade: bool,
) -> Result<(), String> {
    if allow_downgrade
        && (expected.is_none() || version.is_none_or(|value| value.trim().is_empty()))
    {
        return Err(
            "Version replacement requires an explicit version and originating workspace".into(),
        );
    }
    if let Some(version) = version {
        poem_plugins::manifest::parse_plugin_version(version).map_err(|e| e.to_string())?;
    }
    if let Some(expected) = expected {
        if std::fs::canonicalize(expected).map_err(|e| e.to_string())?
            != std::fs::canonicalize(actual).map_err(|e| e.to_string())?
        {
            return Err(
                "Plugin installation workspace changed; reopen the marketplace before retrying"
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn install_reporting_can_be_disabled_by_env_value() {
        assert!(installs_reporting_enabled(None));
        assert!(!installs_reporting_enabled(Some("0")));
        assert!(!installs_reporting_enabled(Some("false")));
        assert!(!installs_reporting_enabled(Some("OFF")));
        assert!(installs_reporting_enabled(Some("1")));
        assert!(installs_reporting_enabled(Some("yes")));
        assert!(installs_reporting_enabled(Some("")));
    }

    #[test]
    fn device_hash_is_stable_per_device_and_not_the_raw_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("device-id");
        let base = Url::parse("https://market.example.com/api/v1/plugins").unwrap();
        let (_, first) =
            install_report_request(&base, "p", "1.0.0", "windows", "x86_64", None, Some(&path))
                .unwrap();
        let (_, second) =
            install_report_request(&base, "p", "1.0.1", "windows", "x86_64", None, Some(&path))
                .unwrap();
        assert_eq!(first["device"], second["device"]);
        let raw = std::fs::read_to_string(&path).unwrap();
        let hash = first["device"].as_str().unwrap();
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains(raw.trim()) && hash != raw.trim());
        let other = Url::parse("https://other.example.com/api/v1/plugins").unwrap();
        let (_, third) =
            install_report_request(&other, "p", "1.0.0", "windows", "x86_64", None, Some(&path))
                .unwrap();
        assert_ne!(first["device"], third["device"]);
        let path2 = dir.path().join("other-id");
        let (_, fresh) =
            install_report_request(&base, "p", "1.0.0", "windows", "x86_64", None, Some(&path2))
                .unwrap();
        assert_ne!(first["device"], fresh["device"]);
    }

    #[test]
    fn disabled_switch_builds_no_request_and_creates_no_device_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device-id");
        let base = Url::parse("https://market.example.com/api/v1/plugins").unwrap();
        for off in ["0", "false", "OFF"] {
            assert!(
                install_report_request(&base, "p", "1.0.0", "w", "x", Some(off), Some(&path))
                    .is_none()
            );
        }
        assert!(!path.exists());
        let (url, body) =
            install_report_request(&base, "p", "1.0.0", "w", "x", Some("1"), Some(&path)).unwrap();
        assert_eq!(url.path(), "/api/v1/plugins/p/installed");
        assert_eq!(body["version"], "1.0.0");
    }

    #[test]
    fn version_replacement_requires_exact_target_and_original_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let actual = temp.path().to_str().unwrap();
        let different = other.path().to_str().unwrap();
        assert!(validate_install_origin(actual, Some(actual), Some("1.0.0"), true).is_ok());
        assert!(validate_install_origin(actual, None, Some("1.0.0"), true).is_err());
        assert!(validate_install_origin(actual, Some(actual), Some(" "), true).is_err());
        assert!(validate_install_origin(actual, Some(actual), Some("*"), true).is_err());
        assert!(validate_install_origin(actual, Some(actual), Some("^1.0.0"), true).is_err());
        assert!(validate_install_origin(actual, Some(different), Some("1.0.0"), true).is_err());
        assert!(validate_install_origin(actual, None, None, false).is_ok());
    }
    use base64::{Engine as _, engine::general_purpose};
    use ring::signature::KeyPair;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    fn envelope(value: impl Serialize) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"success":true,"data":value})).unwrap()
    }
    fn archive(root: &Path, id: &str, version: &str, dependencies: serde_json::Value) -> Vec<u8> {
        let source = root.join(format!("{id}-{version}"));
        std::fs::create_dir(&source).unwrap();
        std::fs::write(
            source.join("plugin.json"),
            serde_json::json!({"name":id,"version":version,"dependencies":dependencies})
                .to_string(),
        )
        .unwrap();
        let manifest = poem_plugins::PluginDiscovery::discover_plugin_dir(&source)
            .unwrap()
            .manifest;
        let output = root.join(format!("{id}-{version}.pvix"));
        poem_plugins::pvix::pack_directory(
            &source,
            &output,
            &poem_plugins::pvix::PvixManifest::from_plugin_manifest(&manifest),
        )
        .unwrap();
        std::fs::read(output).unwrap()
    }
    async fn mock(
        routes: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    ) -> (Url, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!(
            "http://{}/api/v1/plugins",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
                let log = log.clone();
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    let mut buffer = [0u8; 4096];
                    let mut body_start = None;
                    let mut length = 0usize;
                    loop {
                        let count = socket.read(&mut buffer).await.unwrap_or(0);
                        if count == 0 {
                            return;
                        }
                        data.extend_from_slice(&buffer[..count]);
                        if body_start.is_none() {
                            if let Some(index) =
                                data.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                            {
                                body_start = Some(index + 4);
                                let headers = String::from_utf8_lossy(&data[..index]);
                                length = headers
                                    .lines()
                                    .find_map(|line| {
                                        line.split_once(':')
                                            .filter(|(key, _)| {
                                                key.eq_ignore_ascii_case("content-length")
                                            })
                                            .and_then(|(_, value)| value.trim().parse().ok())
                                    })
                                    .unwrap_or(0);
                            }
                        }
                        if body_start.is_some_and(|start| data.len() >= start + length) {
                            break;
                        }
                        if data.len() > 65536 {
                            return;
                        }
                    }
                    let first = String::from_utf8_lossy(&data)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    let parts = first.split_whitespace().collect::<Vec<_>>();
                    if parts.len() < 2 {
                        return;
                    }
                    let mut key = format!("{} {}", parts[0], parts[1].split('?').next().unwrap());
                    if parts[0] == "POST" {
                        if let Ok(body) = serde_json::from_slice::<serde_json::Value>(
                            &data[body_start.unwrap()..],
                        ) {
                            if let Some(version) = body["version"].as_str() {
                                key.push('@');
                                key.push_str(version);
                            }
                        }
                    }
                    log.lock().unwrap().push(key.clone());
                    let response = routes.lock().unwrap().get(&key).cloned();
                    let status = if response.is_some() {
                        "200 OK"
                    } else {
                        "404 Not Found"
                    };
                    let body = response.unwrap_or_default();
                    let _=socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (base, requests, task)
    }
    fn add_archive(
        routes: &mut BTreeMap<String, Vec<u8>>,
        base: &Url,
        key: &ring::signature::Ed25519KeyPair,
        id: &str,
        version: &str,
        bytes: Vec<u8>,
        root: bool,
    ) {
        let info = MarketplaceDownloadInfo {
            plugin_id: id.into(),
            version: version.into(),
            download_url: format!("/files/{id}-{version}"),
            size: bytes.len() as u64,
            sha256: poem_plugins::install_receipt::digest(&bytes),
            signature: general_purpose::STANDARD.encode(key.sign(&bytes).as_ref()),
            signature_algorithm: "ed25519".into(),
            signing_key_id: Some(poem_plugins::install_receipt::digest(
                key.public_key().as_ref(),
            )),
            ..Default::default()
        };
        let suffix = if root {
            String::new()
        } else {
            format!("@{version}")
        };
        routes.insert(
            format!("POST {}/{id}/download{suffix}", base.path()),
            envelope(info),
        );
        routes.insert(format!("GET /files/{id}-{version}"), bytes);
    }
    #[tokio::test]
    async fn selected_marketplace_version_is_exact_and_retains_verified_archive() {
        let client = Client::builder().no_proxy().build().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let routes = Arc::new(Mutex::new(BTreeMap::new()));
        let (base, requests, server) = mock(routes.clone()).await;
        let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[37; 32]).unwrap();
        let policy = root.join("policy.json");
        let mut pinned = poem_plugins::source_policy::Policy::default();
        pinned.keys.insert(
            poem_plugins::install_receipt::digest(key.public_key().as_ref()),
            key.public_key()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );
        poem_plugins::source_policy::save(
            &policy,
            &poem_plugins::source_policy::snapshot(&policy)
                .unwrap()
                .revision,
            &pinned,
        )
        .unwrap();
        let store = root.join("installed");
        std::fs::create_dir(&store).unwrap();
        let mut context = poem_cli::CliContext::from_runtime_config(
            poem_config::ResolvedConfig::new(Default::default(), vec![]),
        )
        .with_workspace_root(root);
        context
            .config
            .insert("plugins.dir".into(), store.display().to_string());
        {
            let mut routes = routes.lock().unwrap();
            routes.insert(
                format!("GET {}/app", base.path()),
                envelope(MarketplacePluginDetail {
                    id: "app".into(),
                    slug: "app".into(),
                    latest_version: "2.0.0".into(),
                    ..Default::default()
                }),
            );
            add_archive(
                &mut routes,
                &base,
                &key,
                "app",
                "1.0.0",
                archive(root, "app", "1.0.0", serde_json::json!([])),
                false,
            );
        }
        let lease = transfers::Lease::start(uuid::Uuid::new_v4().to_string()).unwrap();
        let request = MarketplaceDownloadRequest {
            version: Some("1.0.0".into()),
            platform: Some(current_platform()),
            arch: Some(current_arch()),
            app_version: Some(poem_cli::plugin::plugin_host_version().into()),
            installation_id: None,
            include_prerelease: Some(false),
        };
        let group = prepare_group(
            &client, &base, &context, "app", &request, &lease, &policy, None,
        )
        .await
        .unwrap();
        assert_eq!(group.root_version, "1.0.0");
        assert_eq!(group.input["plan"]["packages"][0]["version"], "1.0.0");
        let owned = group.artifacts[0].archive.path().to_path_buf();
        assert!(owned.is_file());
        let metadata_key = format!("POST {}/app/download@1.0.0", base.path());
        assert!(requests.lock().unwrap().contains(&metadata_key));
        {
            let mut routes = routes.lock().unwrap();
            let mut wrong: serde_json::Value =
                serde_json::from_slice(&routes[&metadata_key]).unwrap();
            wrong["data"]["version"] = "2.0.0".into();
            routes.insert(metadata_key, serde_json::to_vec(&wrong).unwrap());
        }
        assert!(
            prepare_group(
                &client, &base, &context, "app", &request, &lease, &policy, None
            )
            .await
            .err()
            .unwrap()
            .contains("another requested version")
        );
        drop(group);
        assert!(!owned.exists());
        server.abort();
        let _ = server.await;
    }
    #[tokio::test]
    async fn signed_dependency_candidates_backtrack_missing_branch_and_retain_compatible_installed()
    {
        let client = Client::builder().no_proxy().build().unwrap();
        for scenario in [0, 1, 2] {
            let retained = scenario == 1;
            let transitive_conflict = scenario == 2;
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let routes = Arc::new(Mutex::new(BTreeMap::new()));
            let (base, requests, server) = mock(routes.clone()).await;
            let document =
                ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                    .unwrap();
            let key = ring::signature::Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
            let policy = root.join("policy.json");
            let mut pinned = poem_plugins::source_policy::Policy::default();
            pinned.keys.insert(
                poem_plugins::install_receipt::digest(key.public_key().as_ref()),
                key.public_key()
                    .as_ref()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            );
            poem_plugins::source_policy::save(
                &policy,
                &poem_plugins::source_policy::snapshot(&policy)
                    .unwrap()
                    .revision,
                &pinned,
            )
            .unwrap();
            let store = root.join("installed");
            std::fs::create_dir(&store).unwrap();
            if retained || transitive_conflict {
                let dep = store.join("core");
                std::fs::create_dir(&dep).unwrap();
                let dependencies = if transitive_conflict {
                    serde_json::json!([{"name":"bridge","version":"^1.0.0"}])
                } else {
                    serde_json::json!([])
                };
                std::fs::write(dep.join("plugin.json"),serde_json::json!({"name":"core","version":"1.0.0","dependencies":dependencies}).to_string()).unwrap();
                if transitive_conflict {
                    let dep = store.join("bridge");
                    std::fs::create_dir(&dep).unwrap();
                    std::fs::write(
                        dep.join("plugin.json"),
                        r#"{"name":"bridge","version":"1.0.0"}"#,
                    )
                    .unwrap();
                }
            }
            let mut context = poem_cli::CliContext::from_runtime_config(
                poem_config::ResolvedConfig::new(Default::default(), vec![]),
            )
            .with_workspace_root(root);
            context
                .config
                .insert("plugins.dir".into(), store.display().to_string());
            {
                let mut routes = routes.lock().unwrap();
                routes.insert(
                    format!("GET {}/app", base.path()),
                    envelope(MarketplacePluginDetail {
                        id: "app".into(),
                        slug: "app".into(),
                        ..Default::default()
                    }),
                );
                let dependencies = if transitive_conflict {
                    serde_json::json!([{"name":"core","version":"*"},{"name":"bridge","version":"=2.0.0"}])
                } else {
                    serde_json::json!([{"name":"core","version":"^1.0.0"}])
                };
                add_archive(
                    &mut routes,
                    &base,
                    &key,
                    "app",
                    "1.0.0",
                    archive(root, "app", "1.0.0", dependencies),
                    true,
                );
                if transitive_conflict {
                    for (id, version) in [("core", "2.0.0"), ("bridge", "2.0.0")] {
                        routes.insert(
                            format!("GET {}/{id}", base.path()),
                            envelope(MarketplacePluginDetail {
                                id: id.into(),
                                slug: id.into(),
                                ..Default::default()
                            }),
                        );
                        routes.insert(
                            format!("GET {}/{id}/versions", base.path()),
                            envelope(vec![MarketplacePluginVersion {
                                plugin_id: id.into(),
                                version: version.into(),
                                ..Default::default()
                            }]),
                        );
                        let dependencies = if id == "core" {
                            serde_json::json!([{"name":"bridge","version":"^2.0.0"}])
                        } else {
                            serde_json::json!([])
                        };
                        add_archive(
                            &mut routes,
                            &base,
                            &key,
                            id,
                            version,
                            archive(root, id, version, dependencies),
                            false,
                        );
                    }
                } else if !retained {
                    routes.insert(
                        format!("GET {}/core", base.path()),
                        envelope(MarketplacePluginDetail {
                            id: "core".into(),
                            slug: "core".into(),
                            ..Default::default()
                        }),
                    );
                    routes.insert(
                        format!("GET {}/core/versions", base.path()),
                        envelope(vec![
                            MarketplacePluginVersion {
                                plugin_id: "core".into(),
                                version: "1.5.0".into(),
                                ..Default::default()
                            },
                            MarketplacePluginVersion {
                                plugin_id: "core".into(),
                                version: "1.0.0".into(),
                                ..Default::default()
                            },
                        ]),
                    );
                    add_archive(
                        &mut routes,
                        &base,
                        &key,
                        "core",
                        "1.5.0",
                        archive(
                            root,
                            "core",
                            "1.5.0",
                            serde_json::json!([{"name":"missing-branch","version":"*"}]),
                        ),
                        false,
                    );
                    add_archive(
                        &mut routes,
                        &base,
                        &key,
                        "core",
                        "1.0.0",
                        archive(root, "core", "1.0.0", serde_json::json!([])),
                        false,
                    );
                }
            }
            let lease = transfers::Lease::start(uuid::Uuid::new_v4().to_string()).unwrap();
            let request = MarketplaceDownloadRequest {
                version: None,
                platform: Some(current_platform()),
                arch: Some(current_arch()),
                app_version: Some(poem_cli::plugin::plugin_host_version().into()),
                installation_id: None,
                include_prerelease: Some(false),
            };
            let group = prepare_group(
                &client, &base, &context, "app", &request, &lease, &policy, None,
            )
            .await
            .unwrap();
            let packages = group.input["plan"]["packages"].as_array().unwrap();
            assert_eq!(
                packages.len(),
                if retained {
                    1
                } else if transitive_conflict {
                    3
                } else {
                    2
                }
            );
            if retained {
                assert_eq!(group.input["plan"]["retained"][0]["id"], "core");
                assert!(
                    !requests
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|request| request.contains("/core"))
                );
            } else if transitive_conflict {
                assert!(
                    packages
                        .iter()
                        .any(|package| package["id"] == "core" && package["version"] == "2.0.0")
                );
                let requests = requests.lock().unwrap();
                let initial_bridge = requests
                    .iter()
                    .position(|request| request == "GET /files/bridge-2.0.0")
                    .unwrap();
                let expanded_core = requests
                    .iter()
                    .position(|request| request == "GET /api/v1/plugins/core")
                    .unwrap();
                assert!(
                    initial_bridge < expanded_core,
                    "Installed-compatible core must expand only after the retained solve fails"
                );
            } else {
                assert!(
                    packages
                        .iter()
                        .any(|package| package["id"] == "core" && package["version"] == "1.0.0")
                );
                assert!(
                    requests
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|request| request.contains("missing-branch"))
                );
            }
            for artifact in &group.artifacts {
                assert!(artifact.archive.path().is_file());
            }
            server.abort();
            let _ = server.await;
        }
    }
}
