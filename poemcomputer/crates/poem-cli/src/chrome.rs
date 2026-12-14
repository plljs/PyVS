//! Poem in Chrome CLI 审计入口。

use crate::browser::{ExternalCommandRunner, ExternalOpenResult, ProcessExternalCommandRunner};
use crate::{CliContext, CliError};
use poem_chrome::{
    BROWSER_DETECTION_ORDER, ChromePlatform, ChromiumBrowser, browser_data_paths,
    extension_ids_for_user_type, native_messaging_host_dirs, windows_native_host_registry_keys,
};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_bool_field;
use poem_i18n::{t, t_with_params};
use poem_mcp::{
    CHROME_EXTENSION_URL, CHROME_NATIVE_HOST_IDENTIFIER, CHROME_NATIVE_HOST_VERSION,
    ChromeNativeHostInstallAction, ChromeNativeHostInstallPlan, ChromeNativeHostInstallPlatform,
    ChromeSocketPlatform, chrome_native_host_install_plan, chrome_secure_socket_path,
    poem_in_chrome_allowed_tools, validate_chrome_native_host_install_plan,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use url::Url;
use uuid::Uuid;

const CHROME_PERMISSIONS_URL: &str = "https://clau.de/chrome/permissions";
const CHROME_RECONNECT_URL: &str = "https://clau.de/chrome/reconnect";

/// Chrome CLI 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    /// 查看状态。
    Status,
    /// 安装 native host 计划。
    Install,
    /// 切换默认启用配置。
    ToggleDefault,
    /// 显式启用默认配置。
    DefaultOn,
    /// 显式关闭默认配置。
    DefaultOff,
    /// 打开扩展安装页。
    InstallExtension,
    /// 打开重连页。
    Reconnect,
    /// 打开权限管理页。
    ManagePermissions,
}

impl ChromeAction {
    fn parse(action: Option<&str>) -> Result<Self, CliError> {
        match action.unwrap_or("status") {
            "status" => Ok(Self::Status),
            "install" | "setup" => Ok(Self::Install),
            "start" | "stop" => Err(CliError::InvalidInput {
                reason: t("cli.chrome.lifecycleOwned"),
            }),
            "toggle-default" | "default" => Ok(Self::ToggleDefault),
            "default-on" | "on" => Ok(Self::DefaultOn),
            "default-off" | "off" => Ok(Self::DefaultOff),
            "install-extension" | "extension" => Ok(Self::InstallExtension),
            "reconnect" => Ok(Self::Reconnect),
            "manage-permissions" | "permissions" => Ok(Self::ManagePermissions),
            value => Err(CliError::Config {
                reason: t_with_params("cli.unknownChromeAction", &[("value", value)]),
            }),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Install => "install",
            Self::ToggleDefault => "toggle-default",
            Self::DefaultOn => "default-on",
            Self::DefaultOff => "default-off",
            Self::InstallExtension => "install-extension",
            Self::Reconnect => "reconnect",
            Self::ManagePermissions => "manage-permissions",
        }
    }

    fn chrome_url(self) -> Option<&'static str> {
        match self {
            Self::InstallExtension => Some(CHROME_EXTENSION_URL),
            Self::Reconnect => Some(CHROME_RECONNECT_URL),
            Self::ManagePermissions => Some(CHROME_PERMISSIONS_URL),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ChromeInstallApplyResult {
    directories_created: usize,
    files_written: usize,
    files_unchanged: usize,
    registry_values_written: usize,
}

trait ChromeInstallApplier {
    fn apply(
        &mut self,
        plan: &ChromeNativeHostInstallPlan,
    ) -> Result<ChromeInstallApplyResult, String>;
}

struct RealChromeInstallApplier;

#[derive(Debug)]
struct InstalledFileChange {
    path: PathBuf,
    backup: Option<PathBuf>,
}

#[derive(Debug)]
struct RegistryValueChange {
    key: String,
    previous: Option<String>,
}

impl ChromeInstallApplier for RealChromeInstallApplier {
    fn apply(
        &mut self,
        plan: &ChromeNativeHostInstallPlan,
    ) -> Result<ChromeInstallApplyResult, String> {
        apply_chrome_native_host_install_plan(plan)
    }
}

fn apply_chrome_native_host_install_plan(
    plan: &ChromeNativeHostInstallPlan,
) -> Result<ChromeInstallApplyResult, String> {
    validate_chrome_native_host_install_plan(plan).map_err(|error| error.to_string())?;
    let mut result = ChromeInstallApplyResult::default();
    let mut created_directories = Vec::<PathBuf>::new();
    let mut changed_files = Vec::<InstalledFileChange>::new();
    let mut changed_registry = Vec::<RegistryValueChange>::new();

    let applied = (|| {
        for action in &plan.actions {
            match action {
                ChromeNativeHostInstallAction::CreateDir { path } => {
                    let path = PathBuf::from(path);
                    if path.exists() {
                        ensure_real_directory(&path)?;
                    } else {
                        fs::create_dir_all(&path).map_err(|error| {
                            t_with_params(
                                "cli.chrome.couldNotCreate",
                                &[
                                    ("path", &path.display().to_string()),
                                    ("error", &error.to_string()),
                                ],
                            )
                        })?;
                        created_directories.push(path);
                        result.directories_created += 1;
                    }
                }
                ChromeNativeHostInstallAction::WriteWrapper {
                    path,
                    bytes,
                    sha256,
                } => {
                    apply_install_file(
                        Path::new(path),
                        plan.wrapper_script.as_bytes(),
                        *bytes,
                        sha256,
                        &mut changed_files,
                        &mut result,
                    )?;
                }
                ChromeNativeHostInstallAction::WriteManifest {
                    path,
                    bytes,
                    sha256,
                } => {
                    apply_install_file(
                        Path::new(path),
                        plan.manifest_json.as_bytes(),
                        *bytes,
                        sha256,
                        &mut changed_files,
                        &mut result,
                    )?;
                }
                ChromeNativeHostInstallAction::ChmodWrapper { path, mode } => {
                    chmod_install_file(Path::new(path), *mode)?;
                }
                ChromeNativeHostInstallAction::RegisterWindowsNativeHost {
                    registry_key,
                    manifest_path,
                } => {
                    let previous = query_windows_registry_default(registry_key)?;
                    set_windows_registry_default(registry_key, manifest_path)?;
                    changed_registry.push(RegistryValueChange {
                        key: registry_key.clone(),
                        previous,
                    });
                    result.registry_values_written += 1;
                }
            }
        }
        Ok::<(), String>(())
    })();

    if let Err(error) = applied {
        let rollback_errors = rollback_chrome_install(
            &mut changed_files,
            &mut changed_registry,
            &mut created_directories,
        );
        return Err(if rollback_errors.is_empty() {
            error
        } else {
            format!("{error}; rollback errors: {}", rollback_errors.join("; "))
        });
    }

    for change in &changed_files {
        if let Some(backup) = &change.backup {
            fs::remove_file(backup).map_err(|error| {
                t_with_params(
                    "cli.chrome.backupRemoveFailed",
                    &[
                        ("path", &backup.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                )
            })?;
        }
    }
    Ok(result)
}

fn ensure_real_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        t_with_params(
            "cli.chrome.couldNotInspect",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(t_with_params(
            "cli.chrome.notRealDirectory",
            &[("path", &path.display().to_string())],
        ));
    }
    Ok(())
}

fn apply_install_file(
    path: &Path,
    content: &[u8],
    expected_bytes: usize,
    expected_sha256: &str,
    changes: &mut Vec<InstalledFileChange>,
    result: &mut ChromeInstallApplyResult,
) -> Result<(), String> {
    if content.len() != expected_bytes || sha256_hex(content) != expected_sha256 {
        return Err(t_with_params(
            "cli.chrome.contentMismatch",
            &[("path", &path.display().to_string())],
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        t_with_params(
            "cli.chrome.installPathNoParent",
            &[("path", &path.display().to_string())],
        )
    })?;
    ensure_real_directory(parent)?;
    if path.exists() {
        let metadata = fs::symlink_metadata(path).map_err(|error| {
            t_with_params(
                "cli.chrome.couldNotInspect",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(t_with_params(
                "cli.chrome.nativeHostNotRegularFile",
                &[("path", &path.display().to_string())],
            ));
        }
        let existing = fs::read(path).map_err(|error| {
            t_with_params(
                "cli.chrome.couldNotRead",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        if existing == content {
            result.files_unchanged += 1;
            return Ok(());
        }
    }

    let temporary = parent.join(format!(".poem-chrome-install-{}.tmp", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| {
            t_with_params(
                "cli.chrome.couldNotCreate",
                &[
                    ("path", &temporary.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
    file.write_all(content).map_err(|error| {
        t_with_params(
            "cli.chrome.couldNotWrite",
            &[
                ("path", &temporary.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    file.sync_all().map_err(|error| {
        t_with_params(
            "cli.chrome.couldNotFlush",
            &[
                ("path", &temporary.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    drop(file);
    let written = fs::read(&temporary).map_err(|error| {
        t_with_params(
            "cli.chrome.couldNotVerify",
            &[
                ("path", &temporary.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    if written.len() != expected_bytes || sha256_hex(&written) != expected_sha256 {
        let _ = fs::remove_file(&temporary);
        return Err(t_with_params(
            "cli.chrome.atomicWriteVerifyFailed",
            &[("path", &path.display().to_string())],
        ));
    }

    let backup = if path.exists() {
        let backup = parent.join(format!(".poem-chrome-backup-{}.tmp", Uuid::new_v4()));
        fs::rename(path, &backup).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            t_with_params(
                "cli.chrome.couldNotPreserve",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        Some(backup)
    } else {
        None
    };
    if let Err(error) = fs::rename(&temporary, path) {
        if let Some(backup) = &backup {
            let _ = fs::rename(backup, path);
        }
        let _ = fs::remove_file(&temporary);
        return Err(t_with_params(
            "cli.chrome.couldNotCommit",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ));
    }
    changes.push(InstalledFileChange {
        path: path.to_path_buf(),
        backup,
    });
    result.files_written += 1;
    Ok(())
}

fn rollback_chrome_install(
    files: &mut Vec<InstalledFileChange>,
    registry: &mut Vec<RegistryValueChange>,
    directories: &mut Vec<PathBuf>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for change in registry.iter().rev() {
        let rollback = match &change.previous {
            Some(value) => set_windows_registry_default(&change.key, value),
            None => delete_windows_registry_key(&change.key),
        };
        if let Err(error) = rollback {
            errors.push(error);
        }
    }
    for change in files.iter().rev() {
        if change.path.exists()
            && let Err(error) = fs::remove_file(&change.path)
        {
            errors.push(format!(
                "could not remove {}: {error}",
                change.path.display()
            ));
            continue;
        }
        if let Some(backup) = &change.backup
            && let Err(error) = fs::rename(backup, &change.path)
        {
            errors.push(format!(
                "could not restore {}: {error}",
                change.path.display()
            ));
        }
    }
    for directory in directories.iter().rev() {
        if let Err(error) = fs::remove_dir(directory)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            errors.push(format!(
                "could not remove created directory {}: {error}",
                directory.display()
            ));
        }
    }
    errors
}

fn sha256_hex(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

#[cfg(unix)]
fn chmod_install_file(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
        t_with_params(
            "cli.chrome.couldNotChmod",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })
}

#[cfg(not(unix))]
fn chmod_install_file(path: &Path, _mode: u32) -> Result<(), String> {
    Err(t_with_params(
        "cli.chrome.chmodUnsupported",
        &[("path", &path.display().to_string())],
    ))
}

#[cfg(windows)]
fn query_windows_registry_default(key: &str) -> Result<Option<String>, String> {
    let output = Command::new("reg")
        .args(["query", key, "/ve"])
        .output()
        .map_err(|error| {
            t_with_params(
                "cli.chrome.registryQueryFailed",
                &[("key", key), ("error", &error.to_string())],
            )
        })?;
    if !output.status.success() {
        return Ok(None);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.lines().find_map(|line| {
        let (_, value) = line.split_once("REG_SZ")?;
        Some(value.trim().to_string())
    }))
}

#[cfg(not(windows))]
fn query_windows_registry_default(key: &str) -> Result<Option<String>, String> {
    Err(t_with_params(
        "cli.chrome.registryUnsupported",
        &[("key", key)],
    ))
}

#[cfg(windows)]
fn set_windows_registry_default(key: &str, value: &str) -> Result<(), String> {
    let status = Command::new("reg")
        .args(["add", key, "/ve", "/t", "REG_SZ", "/d", value, "/f"])
        .status()
        .map_err(|error| {
            t_with_params(
                "cli.chrome.regAddExecFailed",
                &[("key", key), ("error", &error.to_string())],
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(t_with_params(
            "cli.chrome.regAddFailed",
            &[("key", key), ("status", &status.to_string())],
        ))
    }
}

#[cfg(not(windows))]
fn set_windows_registry_default(key: &str, _value: &str) -> Result<(), String> {
    Err(t_with_params(
        "cli.chrome.registryUnsupported",
        &[("key", key)],
    ))
}

#[cfg(windows)]
fn delete_windows_registry_key(key: &str) -> Result<(), String> {
    let status = Command::new("reg")
        .args(["delete", key, "/f"])
        .status()
        .map_err(|error| {
            t_with_params(
                "cli.chrome.regDeleteExecFailed",
                &[("key", key), ("error", &error.to_string())],
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(t_with_params(
            "cli.chrome.regDeleteFailed",
            &[("key", key), ("status", &status.to_string())],
        ))
    }
}

#[cfg(not(windows))]
fn delete_windows_registry_key(key: &str) -> Result<(), String> {
    Err(t_with_params(
        "cli.chrome.registryUnsupported",
        &[("key", key)],
    ))
}

/// 渲染 Poem in Chrome 命令。
pub fn render_chrome(context: &mut CliContext, action: Option<&str>) -> Result<String, CliError> {
    let mut installer = RealChromeInstallApplier;
    render_chrome_inner(context, action, &mut installer)
}

#[cfg(test)]
fn render_chrome_with_installer(
    context: &mut CliContext,
    action: Option<&str>,
    installer: &mut dyn ChromeInstallApplier,
) -> Result<String, CliError> {
    render_chrome_inner(context, action, installer)
}

fn render_chrome_inner(
    context: &mut CliContext,
    action: Option<&str>,
    installer: &mut dyn ChromeInstallApplier,
) -> Result<String, CliError> {
    let action = ChromeAction::parse(action)?;
    if matches!(
        action,
        ChromeAction::ToggleDefault | ChromeAction::DefaultOn | ChromeAction::DefaultOff
    ) {
        return render_chrome_default_setting(context, action);
    }
    if action.chrome_url().is_some() {
        return render_chrome_url_action(context, action, &ProcessExternalCommandRunner);
    }
    let platform = current_socket_platform();
    let username = context
        .config
        .get("username")
        .cloned()
        .unwrap_or_else(|| "poem".to_string());
    let pid = std::process::id();
    let socket_path = chrome_secure_socket_path(platform, &username, pid);
    let executable = chrome_native_host_command(context)?;
    let install_platform = current_install_platform();
    let chrome_platform = current_chrome_platform();
    let install_root = chrome_install_root(context);
    let home_root = chrome_home_root(context);
    let app_data = context
        .config
        .get("chrome.appData")
        .or_else(|| context.config.get("APPDATA"))
        .map(PathBuf::from);
    let user_type = context.config.get("userType").map(String::as_str);
    let browser_paths = browser_data_paths(chrome_platform, &home_root);
    let extension_ids = extension_ids_for_user_type(user_type);
    let native_host_dirs =
        native_messaging_host_dirs(chrome_platform, &home_root, app_data.as_deref());
    let windows_registry_keys = if chrome_platform == ChromePlatform::Windows {
        windows_native_host_registry_keys()
    } else {
        Vec::new()
    };
    let install_plan = chrome_native_host_install_plan(
        install_platform,
        &install_root,
        &executable,
        user_type == Some("ant"),
    )
    .map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;
    let install_apply = if action == ChromeAction::Install {
        if !context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        Some(
            installer
                .apply(&install_plan)
                .map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "cli.chrome.installRolledBack",
                        &[("error", &error.to_string())],
                    ),
                })?,
        )
    } else {
        None
    };

    let mut lines = Vec::new();
    lines.push("chrome: plan".to_string());
    lines.push(format!("action={}", action.as_str()));
    lines.push(format!("native_host_id={CHROME_NATIVE_HOST_IDENTIFIER}"));
    lines.push(format!("native_host_version={CHROME_NATIVE_HOST_VERSION}"));
    lines.push(format!("extension_url={CHROME_EXTENSION_URL}"));
    lines.push(format!(
        "socket_platform={}",
        render_socket_platform(platform)
    ));
    lines.push(format!("socket_path={socket_path}"));
    lines.push(format!(
        "install_platform={}",
        render_install_platform(install_platform)
    ));
    lines.push(format!(
        "browser_discovery_platform={}",
        render_chrome_platform(chrome_platform)
    ));
    lines.push(format!("browser_data_paths={}", browser_paths.len()));
    lines.push(format!(
        "browser_data_path[0]={}",
        browser_paths
            .first()
            .map(|path| format!("{}:{}", path.browser.as_str(), path.path.display()))
            .unwrap_or_else(|| "<none>".to_string())
    ));
    lines.push(format!("extension_ids={}", extension_ids.len()));
    lines.push(format!(
        "extension_id[0]={}",
        extension_ids.first().copied().unwrap_or("<none>")
    ));
    lines.push(format!("native_host_dirs={}", native_host_dirs.len()));
    lines.push(format!(
        "native_host_dir[0]={}",
        native_host_dirs
            .first()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<none>".to_string())
    ));
    lines.push(format!(
        "windows_registry_keys={}",
        windows_registry_keys.len()
    ));
    lines.push(format!(
        "windows_registry_key[0]={}",
        windows_registry_keys
            .first()
            .map(|key| format!("{}:{}", key.browser.as_str(), key.key))
            .unwrap_or_else(|| "<none>".to_string())
    ));
    lines.push(format!("manifest_path={}", install_plan.manifest_path));
    lines.push(format!("manifest_host_path={}", install_plan.manifest.path));
    lines.push(format!("wrapper_path={}", install_plan.wrapper_path));
    lines.push(format!(
        "allowed_origins={}",
        install_plan.manifest.allowed_origins.len()
    ));
    lines.push(format!(
        "allowed_tools={}",
        poem_in_chrome_allowed_tools().len()
    ));
    lines.push(format!(
        "manifest_bytes={}",
        install_plan.manifest_json.len()
    ));
    lines.push(format!("manifest_sha256={}", install_plan.manifest_sha256));
    lines.push(format!(
        "wrapper_bytes={}",
        install_plan.wrapper_script.len()
    ));
    lines.push(format!("wrapper_sha256={}", install_plan.wrapper_sha256));
    lines.push(format!("install_actions={}", install_plan.actions.len()));
    lines.push(format!("install_applied={}", install_apply.is_some()));
    lines.push(format!(
        "install_directories_created={}",
        install_apply
            .as_ref()
            .map(|result| result.directories_created)
            .unwrap_or(0)
    ));
    lines.push(format!(
        "install_files_written={}",
        install_apply
            .as_ref()
            .map(|result| result.files_written)
            .unwrap_or(0)
    ));
    lines.push(format!(
        "install_files_unchanged={}",
        install_apply
            .as_ref()
            .map(|result| result.files_unchanged)
            .unwrap_or(0)
    ));
    lines.push(format!(
        "install_registry_values_written={}",
        install_apply
            .as_ref()
            .map(|result| result.registry_values_written)
            .unwrap_or(0)
    ));
    lines.push("native_host_lifecycle_owner=chrome".to_string());
    lines.push("listener_bound_by_cli=false".to_string());
    lines.push("executes_browser=false".to_string());
    lines.push("legacy_runtime=PoemInChromeMenu/Dialog/Select".to_string());
    lines.push("requires=openBrowser/openInChrome,isChromeExtensionInstalled,saveGlobalConfig,connected MCP client AppState,extension permission pages".to_string());

    let rendered = lines.join("\n");
    match action {
        ChromeAction::Status => Ok(rendered),
        ChromeAction::Install => Ok(rendered),
        ChromeAction::ToggleDefault | ChromeAction::DefaultOn | ChromeAction::DefaultOff => {
            Err(CliError::Config {
                reason: format!(
                    "{rendered}\nchrome: fail-closed\naction={}\nreason=default-setting actions (ToggleDefault/DefaultOn/DefaultOff) are handled by render_chrome_default_setting_action(), not render_chrome_url_action(); they write to TS user settings and return before reaching URL action plan rendering",
                    action.as_str()
                ),
            })
        }
        ChromeAction::InstallExtension
        | ChromeAction::Reconnect
        | ChromeAction::ManagePermissions => Err(CliError::Config {
            reason: format!(
                "{rendered}\nchrome: fail-closed\naction={}\nreason=URL-based actions ({:?}) require browser-native lifecycle management (extension host, socket connection, permission UI) that the Rust CLI does not implement; returning explicit fail-closed error with full context",
                action.as_str(),
                action
            ),
        }),
    }
}

fn render_chrome_url_action(
    context: &CliContext,
    action: ChromeAction,
    runner: &dyn ExternalCommandRunner,
) -> Result<String, CliError> {
    render_chrome_url_action_for_platform(context, action, current_chrome_platform(), runner)
}

fn render_chrome_url_action_for_platform(
    context: &CliContext,
    action: ChromeAction,
    platform: ChromePlatform,
    runner: &dyn ExternalCommandRunner,
) -> Result<String, CliError> {
    let url = action.chrome_url().ok_or_else(|| CliError::Config {
        reason: t_with_params("cli.chrome.actionNoUrl", &[("action", action.as_str())]),
    })?;
    let home_root = chrome_home_root(context);
    match open_in_chrome_with_runner(url, platform, &home_root, runner) {
        Ok(result) if result.open_result.success() => Ok(result.render(action, url, true, None)),
        Ok(result) => Ok(result.render(
            action,
            url,
            false,
            Some(render_open_failure(&result.open_result)),
        )),
        Err(error) => Ok(format!(
            "chrome: browser-open\naction={}\nurl={url}\nbrowser_opened=false\nbrowser_error={error}",
            action.as_str()
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChromeOpenInBrowserResult {
    browser: ChromiumBrowser,
    open_result: ExternalOpenResult,
}

impl ChromeOpenInBrowserResult {
    fn render(
        &self,
        action: ChromeAction,
        url: &str,
        opened: bool,
        error: Option<String>,
    ) -> String {
        format!(
            "chrome: browser-open\naction={}\nurl={url}\nopen_in_chrome=true\nbrowser={}\nbrowser_name={}\nbrowser_opened={opened}\nprogram={}\nargs={}\nexit_code={}\nbrowser_error={}",
            action.as_str(),
            self.browser.as_str(),
            self.browser.display_name(),
            self.open_result.program,
            self.open_result.args.join(" "),
            self.open_result
                .exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "<none>".to_string()),
            error.unwrap_or_else(|| "<none>".to_string())
        )
    }
}

fn open_in_chrome_with_runner(
    raw_url: &str,
    platform: ChromePlatform,
    home: &std::path::Path,
    runner: &dyn ExternalCommandRunner,
) -> Result<ChromeOpenInBrowserResult, String> {
    validate_chrome_url(raw_url)?;
    let browser = detect_available_chromium_browser(platform, home, runner)
        .ok_or_else(|| t("cli.chrome.noChromiumBrowser"))?;
    let open_result = match platform {
        ChromePlatform::Macos => {
            let args = vec![
                "-a".to_string(),
                browser.macos_app_name().to_string(),
                raw_url.to_string(),
            ];
            ExternalOpenResult {
                program: "open".to_string(),
                exit_code: runner.run("open", &args)?,
                args,
            }
        }
        ChromePlatform::Windows => {
            let args = vec!["url,OpenURL".to_string(), raw_url.to_string()];
            ExternalOpenResult {
                program: "rundll32".to_string(),
                exit_code: runner.run("rundll32", &args)?,
                args,
            }
        }
        ChromePlatform::Linux => {
            let mut last = None;
            for binary in browser.linux_binaries() {
                let args = vec![raw_url.to_string()];
                let exit_code = runner.run(binary, &args)?;
                let result = ExternalOpenResult {
                    program: (*binary).to_string(),
                    args,
                    exit_code,
                };
                if result.success() {
                    return Ok(ChromeOpenInBrowserResult {
                        browser,
                        open_result: result,
                    });
                }
                last = Some(result);
            }
            last.ok_or_else(|| format!("{} has no Linux launch binaries", browser.display_name()))?
        }
    };
    Ok(ChromeOpenInBrowserResult {
        browser,
        open_result,
    })
}

fn detect_available_chromium_browser(
    platform: ChromePlatform,
    home: &std::path::Path,
    runner: &dyn ExternalCommandRunner,
) -> Option<ChromiumBrowser> {
    for browser in BROWSER_DETECTION_ORDER {
        match platform {
            ChromePlatform::Macos => {
                let app = std::path::Path::new("/Applications")
                    .join(format!("{}.app", browser.macos_app_name()));
                if app.is_dir() {
                    return Some(browser);
                }
            }
            ChromePlatform::Windows => {
                if windows_browser_data_path(home, browser).is_dir() {
                    return Some(browser);
                }
            }
            ChromePlatform::Linux => {
                for binary in browser.linux_binaries() {
                    if runner
                        .run(binary, &["--version".to_string()])
                        .ok()
                        .flatten()
                        == Some(0)
                    {
                        return Some(browser);
                    }
                }
            }
        }
    }
    None
}

fn windows_browser_data_path(home: &std::path::Path, browser: ChromiumBrowser) -> PathBuf {
    browser_data_paths(ChromePlatform::Windows, home)
        .into_iter()
        .find(|path| path.browser == browser)
        .map(|path| path.path)
        .unwrap_or_else(|| home.to_path_buf())
}

fn validate_chrome_url(raw_url: &str) -> Result<(), String> {
    let parsed = Url::parse(raw_url)
        .map_err(|_| t_with_params("cli.chrome.invalidUrlFormat", &[("url", raw_url)]))?;
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        protocol => Err(t_with_params(
            "cli.chrome.invalidUrlProtocol",
            &[("protocol", protocol)],
        )),
    }
}

fn render_open_failure(result: &ExternalOpenResult) -> String {
    format!(
        "browser command failed: program={} args={} exit_code={}",
        result.program,
        result.args.join(" "),
        result
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "<none>".to_string())
    )
}

fn render_chrome_default_setting(
    context: &mut CliContext,
    action: ChromeAction,
) -> Result<String, CliError> {
    let current = chrome_default_enabled(context);
    let new_value = match action {
        ChromeAction::ToggleDefault => !current,
        ChromeAction::DefaultOn => true,
        ChromeAction::DefaultOff => false,
        // Non-default-setting actions reach this function via caller bug; return
        // explicit fail-closed error rather than silently using the wrong value.
        other => {
            return Err(CliError::Config {
                reason: format!(
                    "chrome default-setting: fail-closed\naction={}\nreason=ChromeAction {:?} is not a default-setting action (ToggleDefault/DefaultOn/DefaultOff); caller passed wrong action to render_chrome_default_setting_action",
                    action.as_str(),
                    other
                ),
            });
        }
    };

    let settings_path = writable_user_settings_path(context).ok_or_else(|| CliError::Config {
        reason: format!(
            "chrome default-setting: fail-closed\naction={}\npoemInChromeDefaultEnabled_previous={current}\npoemInChromeDefaultEnabled_requested={new_value}\nconfig_persisted=false\nreason=no writable TS user settings source is available; Rust CLI will not mutate only context.config and report poemInChromeDefaultEnabled as changed",
            action.as_str()
        ),
    })?;
    persist_legacy_bool_field(&settings_path, "poemInChromeDefaultEnabled", new_value).map_err(
        |error| CliError::Config {
            reason: format!(
                "chrome default-setting: fail-closed\naction={}\npoemInChromeDefaultEnabled_previous={current}\npoemInChromeDefaultEnabled_requested={new_value}\nconfig_persisted=false\nconfig_error={error}",
                action.as_str()
            ),
        },
    )?;
    context.config.insert(
        "poemInChromeDefaultEnabled".to_string(),
        new_value.to_string(),
    );

    Ok(format!(
        "chrome: default-setting\naction={}\npoemInChromeDefaultEnabled_previous={current}\npoemInChromeDefaultEnabled={new_value}\nconfig_persisted=true\nconfig_path={}\nexecutes_browser=false\nextension_runtime=unneeded\nreason=legacy TS toggle-default only updates poemInChromeDefaultEnabled; browser, extension, and MCP AppState runtimes are not executed",
        action.as_str(),
        settings_path.display()
    ))
}

fn chrome_default_enabled(context: &CliContext) -> bool {
    context
        .config
        .get("poemInChromeDefaultEnabled")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

fn writable_user_settings_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
        .or_else(|| {
            std::env::var_os("POEM_CONFIG_DIR")
                .map(PathBuf::from)
                .map(|dir| dir.join("settings.json"))
        })
}

/// 渲染 Poem in Chrome MCP 二进制入口状态。
///
/// 真实进程入口位于 `main.rs`，直接读写 stdin/stdout 的 native messaging frame；
/// 库层只返回可审计说明，避免在普通 CLI 输出中写入二进制帧。
pub fn render_chrome_mcp_entry() -> String {
    [
        "poem-in-chrome-mcp: stdio-entry",
        "frame_loop=poem_mcp::run_chrome_mcp_bridge_frame_loop",
        "input=chrome-native-message-frames",
        "output=chrome-native-message-frames",
        "executes_browser=false",
    ]
    .join("\n")
}

/// 渲染 Chrome native host 二进制入口状态。
///
/// 真实进程入口位于 `main.rs`，直接读写 Chrome native messaging frame；
/// 库层只返回可审计说明，避免普通 CLI 路径写入二进制帧。
pub fn render_chrome_native_host_entry() -> String {
    [
        "chrome-native-host: stdio-entry",
        "frame_loop=poem_mcp::run_chrome_native_host_frame_loop",
        "input=chrome-native-message-frames",
        "output=chrome-native-message-frames",
        "executes_browser=false",
    ]
    .join("\n")
}

fn current_socket_platform() -> ChromeSocketPlatform {
    if cfg!(windows) {
        ChromeSocketPlatform::Windows
    } else {
        ChromeSocketPlatform::Unix
    }
}

fn current_install_platform() -> ChromeNativeHostInstallPlatform {
    if cfg!(windows) {
        ChromeNativeHostInstallPlatform::Windows
    } else if cfg!(target_os = "macos") {
        ChromeNativeHostInstallPlatform::Macos
    } else {
        ChromeNativeHostInstallPlatform::Linux
    }
}

fn current_chrome_platform() -> ChromePlatform {
    if cfg!(windows) {
        ChromePlatform::Windows
    } else if cfg!(target_os = "macos") {
        ChromePlatform::Macos
    } else {
        ChromePlatform::Linux
    }
}

fn render_socket_platform(platform: ChromeSocketPlatform) -> &'static str {
    match platform {
        ChromeSocketPlatform::Windows => "windows",
        ChromeSocketPlatform::Unix => "unix",
    }
}

fn render_chrome_platform(platform: ChromePlatform) -> &'static str {
    match platform {
        ChromePlatform::Windows => "windows",
        ChromePlatform::Macos => "macos",
        ChromePlatform::Linux => "linux",
    }
}

fn render_install_platform(platform: ChromeNativeHostInstallPlatform) -> &'static str {
    match platform {
        ChromeNativeHostInstallPlatform::Windows => "windows",
        ChromeNativeHostInstallPlatform::Macos => "macos",
        ChromeNativeHostInstallPlatform::Linux => "linux",
    }
}

fn chrome_native_host_command(context: &CliContext) -> Result<String, CliError> {
    if let Some(command) = context.config.get("chrome.nativeHostCommand") {
        if command.trim().is_empty() {
            return Err(CliError::Config {
                reason: t("cli.chrome.nativeHostEmpty"),
            });
        }
        return Ok(command.clone());
    }
    let executable = std::env::current_exe().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.chrome.currentExeUnresolved",
            &[("error", &error.to_string())],
        ),
    })?;
    Ok(format!("\"{}\" --chrome-native-host", executable.display()))
}

fn chrome_install_root(context: &CliContext) -> PathBuf {
    if let Some(path) = context.config.get("chrome.nativeHostInstallRoot") {
        return PathBuf::from(path);
    }
    if cfg!(windows) {
        context
            .config
            .get("LOCALAPPDATA")
            .or_else(|| context.config.get("APPDATA"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
            .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .map(|home| home.join("AppData").join("Local"))
            })
            .unwrap_or_else(|| context.workspace_root.clone())
    } else {
        context
            .config
            .get("home")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| context.workspace_root.clone())
    }
}

fn chrome_home_root(context: &CliContext) -> PathBuf {
    context
        .config
        .get("home")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| context.workspace_root.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeChromeInstallApplier {
        calls: Vec<ChromeNativeHostInstallPlan>,
        error: Option<String>,
    }

    impl ChromeInstallApplier for FakeChromeInstallApplier {
        fn apply(
            &mut self,
            plan: &ChromeNativeHostInstallPlan,
        ) -> Result<ChromeInstallApplyResult, String> {
            self.calls.push(plan.clone());
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            Ok(ChromeInstallApplyResult {
                directories_created: 1,
                files_written: 2,
                files_unchanged: 0,
                registry_values_written: usize::from(cfg!(windows)),
            })
        }
    }

    #[derive(Default)]
    struct FakeExternalRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
        version_success: Vec<&'static str>,
        launch_exit_code: i32,
    }

    impl ExternalCommandRunner for FakeExternalRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<Option<i32>, String> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            if args == ["--version".to_string()] {
                return Ok(if self.version_success.contains(&program) {
                    Some(0)
                } else {
                    Some(1)
                });
            }
            Ok(Some(self.launch_exit_code))
        }
    }

    #[test]
    fn chrome_status_uses_native_host_model() {
        let mut context = CliContext::snapshot();
        let output = render_chrome(&mut context, None).unwrap();
        assert!(output.contains("chrome: plan"));
        assert!(output.contains("native_host_id=com.poemai.poem_code_browser_extension"));
        assert!(output.contains("browser_discovery_platform="));
        assert!(output.contains("browser_data_paths="));
        assert!(output.contains("extension_ids=1"));
        assert!(output.contains("extension_id[0]=fcoeoabgfenejglbffodgkkbkcdhcgfn"));
        assert!(output.contains("native_host_dirs="));
        assert!(output.contains("manifest_host_path="));
        assert!(output.contains("manifest_sha256="));
        assert!(output.contains("windows_registry_keys="));
        assert!(output.contains("executes_browser=false"));
        assert!(output.contains("native_host_lifecycle_owner=chrome"));
        assert!(output.contains("listener_bound_by_cli=false"));
    }

    #[test]
    fn open_in_chrome_linux_detects_first_available_browser_and_launches_it() {
        let runner = FakeExternalRunner {
            calls: Mutex::new(Vec::new()),
            version_success: vec!["brave-browser"],
            launch_exit_code: 0,
        };

        let result = open_in_chrome_with_runner(
            "https://poem.ai/chrome",
            ChromePlatform::Linux,
            std::path::Path::new("/home/alice"),
            &runner,
        )
        .unwrap();

        assert_eq!(result.browser, ChromiumBrowser::Brave);
        assert_eq!(result.open_result.program, "brave-browser");
        assert!(result.open_result.success());
        let calls = runner.calls.lock().unwrap();
        assert!(calls.iter().any(|(program, args)| {
            program == "google-chrome" && args == &vec!["--version".to_string()]
        }));
        assert!(calls.iter().any(|(program, args)| {
            program == "brave-browser" && args == &vec!["https://poem.ai/chrome".to_string()]
        }));
    }

    #[test]
    fn open_in_chrome_rejects_invalid_url_without_running_command() {
        let runner = FakeExternalRunner::default();

        let error = open_in_chrome_with_runner(
            "file:///tmp/chrome.html",
            ChromePlatform::Linux,
            std::path::Path::new("/home/alice"),
            &runner,
        )
        .unwrap_err();

        assert!(error.contains("Invalid URL protocol"));
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn chrome_install_extension_action_opens_real_chrome_url_boundary() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("home".to_string(), "/home/alice".to_string());
        let runner = FakeExternalRunner {
            calls: Mutex::new(Vec::new()),
            version_success: vec!["google-chrome"],
            launch_exit_code: 0,
        };

        let output = render_chrome_url_action_for_platform(
            &context,
            ChromeAction::InstallExtension,
            ChromePlatform::Linux,
            &runner,
        )
        .unwrap();

        assert!(output.contains("action=install-extension"));
        assert!(output.contains("url=https://poem.ai/chrome"));
        assert!(output.contains("open_in_chrome=true"));
        assert!(output.contains("browser_opened=true"));
        assert!(output.contains("browser=chrome"));
    }

    #[test]
    fn chrome_reconnect_action_reports_browser_failure() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("home".to_string(), "/home/alice".to_string());
        let runner = FakeExternalRunner {
            calls: Mutex::new(Vec::new()),
            version_success: vec!["google-chrome"],
            launch_exit_code: 42,
        };

        let output = render_chrome_url_action_for_platform(
            &context,
            ChromeAction::Reconnect,
            ChromePlatform::Linux,
            &runner,
        )
        .unwrap();

        assert!(output.contains("action=reconnect"));
        assert!(output.contains("url=https://clau.de/chrome/reconnect"));
        assert!(output.contains("browser_opened=false"));
        assert!(output.contains("exit_code=42"));
    }

    #[test]
    fn chrome_install_applies_native_host_install_plan() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "chrome.nativeHostInstallRoot".to_string(),
            "/home/alice".to_string(),
        );
        context.config.insert(
            "chrome.nativeHostCommand".to_string(),
            r#""/usr/bin/poem" --chrome-native-host"#.to_string(),
        );
        let mut installer = FakeChromeInstallApplier::default();

        let output =
            render_chrome_with_installer(&mut context, Some("install"), &mut installer).unwrap();

        assert_eq!(installer.calls.len(), 1);
        assert_eq!(
            installer.calls[0].native_host_command,
            r#""/usr/bin/poem" --chrome-native-host"#
        );
        assert!(output.contains("action=install"));
        assert!(output.contains("manifest_path="));
        assert!(output.contains("manifest_host_path="));
        assert!(output.contains("wrapper_path="));
        assert!(output.contains("manifest_bytes="));
        assert!(output.contains("manifest_sha256="));
        assert!(output.contains("wrapper_sha256="));
        assert!(output.contains("install_actions="));
        assert!(output.contains("install_applied=true"));
        assert!(output.contains("install_files_written=2"));
        assert!(output.contains("browser_data_path[0]="));
        assert!(output.contains("native_host_dir[0]="));
        assert!(output.contains("executes_browser=false"));
        assert!(output.contains("listener_bound_by_cli=false"));
        assert!(!output.contains("fail-closed"));
    }

    #[test]
    fn chrome_install_file_applier_is_atomic_and_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let mut plan = chrome_native_host_install_plan(
            ChromeNativeHostInstallPlatform::Windows,
            temp.path(),
            r#""C:\Program Files\Poem\poem.exe" --chrome-native-host"#,
            false,
        )
        .unwrap();
        plan.actions.retain(|action| {
            !matches!(
                action,
                ChromeNativeHostInstallAction::RegisterWindowsNativeHost { .. }
            )
        });

        let first = apply_chrome_native_host_install_plan(&plan).unwrap();
        assert_eq!(first.files_written, 2);
        assert_eq!(
            fs::read_to_string(&plan.wrapper_path).unwrap(),
            plan.wrapper_script
        );
        assert_eq!(
            fs::read_to_string(&plan.manifest_path).unwrap(),
            plan.manifest_json
        );

        let second = apply_chrome_native_host_install_plan(&plan).unwrap();
        assert_eq!(second.files_written, 0);
        assert_eq!(second.files_unchanged, 2);
    }

    #[test]
    fn chrome_install_file_applier_rolls_back_on_late_failure() {
        let temp = tempfile::tempdir().unwrap();
        let blocker = temp.path().join("not-a-directory");
        fs::write(&blocker, "blocker").unwrap();
        let mut plan = chrome_native_host_install_plan(
            ChromeNativeHostInstallPlatform::Windows,
            temp.path(),
            r#""C:\Poem\poem.exe" --chrome-native-host"#,
            false,
        )
        .unwrap();
        plan.actions.retain(|action| {
            !matches!(
                action,
                ChromeNativeHostInstallAction::RegisterWindowsNativeHost { .. }
            )
        });
        plan.actions.push(ChromeNativeHostInstallAction::CreateDir {
            path: blocker.display().to_string(),
        });

        let error = apply_chrome_native_host_install_plan(&plan).unwrap_err();

        assert!(error.contains("not a real directory"));
        assert!(!Path::new(&plan.wrapper_path).exists());
        assert!(!Path::new(&plan.manifest_path).exists());
        assert_eq!(fs::read_to_string(blocker).unwrap(), "blocker");
    }

    #[test]
    fn chrome_ant_user_exposes_internal_extension_ids_like_ts_setup() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("userType".to_string(), "ant".to_string());

        let output = render_chrome(&mut context, Some("status")).unwrap();

        assert!(output.contains("extension_ids=3"));
        assert!(output.contains("extension_id[0]=fcoeoabgfenejglbffodgkkbkcdhcgfn"));
    }

    #[test]
    fn chrome_install_rejects_empty_native_host_command() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("chrome.nativeHostCommand".to_string(), " ".to_string());

        let error = render_chrome(&mut context, Some("install")).unwrap_err();

        assert!(error.to_string().contains("cannot be empty"));
    }

    #[test]
    fn chrome_toggle_default_fails_closed_without_user_settings_path() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
            std::env::remove_var("CLAUDE_CONFIG_DIR");
        }
        let mut context = CliContext::snapshot();

        let error = render_chrome(&mut context, Some("toggle-default")).unwrap_err();
        let output = error.to_string();

        assert!(output.contains("chrome default-setting: fail-closed"));
        assert!(output.contains("action=toggle-default"));
        assert!(output.contains("poemInChromeDefaultEnabled_previous=false"));
        assert!(output.contains("poemInChromeDefaultEnabled_requested=true"));
        assert!(output.contains("config_persisted=false"));
        assert!(output.contains("will not mutate only context.config"));
        assert_eq!(context.config.get("poemInChromeDefaultEnabled"), None);
    }

    #[test]
    fn chrome_default_setting_persists_user_settings_like_ts() {
        let _lock = crate::test_env::lock();
        use poem_config::{
            ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
        };

        let dir = std::env::temp_dir().join(format!(
            "poem-cli-chrome-default-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"poemInChromeDefaultEnabled":true,"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("poemInChromeDefaultEnabled".to_string(), "true".to_string());
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.clone()),
            )],
        );

        let output = render_chrome(&mut context, Some("default-off")).unwrap();

        assert!(output.contains("config_persisted=true"));
        assert!(output.contains("poemInChromeDefaultEnabled=false"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["poemInChromeDefaultEnabled"], false);
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chrome_rejects_cli_owned_start_and_stop_lifecycle() {
        let mut context = CliContext::snapshot();
        for action in ["start", "stop"] {
            let error = render_chrome(&mut context, Some(action)).unwrap_err();
            assert!(error.to_string().contains("Chrome owns"));
            assert!(error.to_string().contains("chrome reconnect"));
        }
    }

    #[test]
    fn chrome_mcp_entry_reports_real_stdio_frame_loop() {
        let output = render_chrome_mcp_entry();
        assert!(output.contains("poem-in-chrome-mcp: stdio-entry"));
        assert!(output.contains("run_chrome_mcp_bridge_frame_loop"));
    }

    #[test]
    fn chrome_native_host_entry_reports_real_stdio_frame_loop() {
        let output = render_chrome_native_host_entry();
        assert!(output.contains("chrome-native-host: stdio-entry"));
        assert!(output.contains("run_chrome_native_host_frame_loop"));
    }
}
