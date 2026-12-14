use crate::{CliContext, CliError};
use poem_config::commands::persist_legacy_bool_field;
use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const NATIVE_CSIU_TERMINALS: &[(&str, &str)] = &[
    ("ghostty", "Ghostty"),
    ("kitty", "Kitty"),
    ("iTerm.app", "iTerm2"),
    ("WezTerm", "WezTerm"),
    ("WarpTerminal", "Warp"),
];

const VSCODE_KEYBINDING_JSON: &str = r#"{
    "key": "shift+enter",
    "command": "workbench.action.terminal.sendSequence",
    "args": { "text": "\u001b\r" },
    "when": "terminalFocus"
  }"#;

const ALACRITTY_KEYBINDING: &str = r#"[[keyboard.bindings]]
key = "Return"
mods = "Shift"
chars = "\u001B\r""#;

const APPLE_TERMINAL_SETUP_IN_PROGRESS: &str = "appleTerminalSetupInProgress";
const APPLE_TERMINAL_BACKUP_PATH: &str = "appleTerminalBackupPath";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppleTerminalRecoveryStatus {
    NoBackup,
    Restored(PathBuf),
    Failed(PathBuf, String),
}

/// Render the legacy `/terminal-setup` command boundary.
///
/// 旧版 TS 命令有两个不会修改用户配置的纯分支：
/// 原生 CSI-u 终端返回成功的空操作消息，不支持的
/// 终端返回设置指南。基于文件的编辑器/终端目标
/// written directly; Apple Terminal uses `defaults` and PlistBuddy with an
/// exported backup that is restored if any profile mutation fails.
pub fn render_terminal_setup(
    context: &CliContext,
    alias: Option<&str>,
) -> Result<String, CliError> {
    let env_values: BTreeMap<String, String> = std::env::vars().collect();
    render_terminal_setup_from_env_values(context, &env_values, alias)
}

fn render_terminal_setup_from_env_values(
    context: &CliContext,
    env_values: &BTreeMap<String, String>,
    alias: Option<&str>,
) -> Result<String, CliError> {
    let terminal = detect_terminal(env_values);
    let terminal_name = terminal.as_deref().unwrap_or("your current terminal");
    let platform = detect_platform(env_values);
    let mut lines = vec![
        "terminal-setup".to_string(),
        format!("terminal={terminal_name}"),
        format!("platform={platform}"),
    ];
    if let Some(alias) = alias.filter(|alias| *alias != "terminal-setup") {
        lines.push(format!("alias={alias}"));
    }

    if let Some(display) = native_csiu_terminal_display_name(terminal.as_deref()) {
        lines.push("result=no-configuration-needed".to_string());
        lines.push(format!(
            "message=Shift+Enter is natively supported in {display}.\n\nNo configuration needed. Just use Shift+Enter to add newlines."
        ));
        return Ok(lines.join("\n"));
    }

    if !should_offer_terminal_setup(terminal.as_deref(), &platform) {
        lines.push("result=unsupported-terminal-guidance".to_string());
        lines.push(format!(
            "message={}",
            unsupported_terminal_message(terminal_name, &platform)
        ));
        return Ok(lines.join("\n"));
    }

    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let user_settings_path = crate::settings_path::writable_user_settings_path(context);
    if let Some(output) = install_terminal_binding(
        terminal.as_deref(),
        env_values,
        user_settings_path.as_deref(),
    )
    .map_err(|error| CliError::Config { reason: error })?
    {
        if let Some(settings_path) = user_settings_path {
            let installed_key = if terminal.as_deref() == Some("Apple_Terminal") {
                "optionAsMetaKeyInstalled"
            } else {
                "shiftEnterKeyBindingInstalled"
            };
            persist_legacy_bool_field(&settings_path, installed_key, true).map_err(|error| {
                CliError::Config {
                    reason: error.to_string(),
                }
            })?;
            lines.push(format!("global_settings_path={}", settings_path.display()));
        } else {
            lines.push(
                "global_settings=not-updated; reason=no writable user settings path".to_string(),
            );
        }
        lines.push("result=installed".to_string());
        lines.push(output);
        lines.push("project_onboarding=not-run; shell_completion=not-run".to_string());
        return Ok(lines.join("\n"));
    }

    Err(CliError::Config {
        reason: format!(
            "{}\nresult=fail-closed\nreason=no terminal installer matched the detected terminal",
            lines.join("\n")
        ),
    })
}

fn native_csiu_terminal_display_name(terminal: Option<&str>) -> Option<&'static str> {
    let terminal = terminal?;
    NATIVE_CSIU_TERMINALS
        .iter()
        .find_map(|(key, display)| (*key == terminal).then_some(*display))
}

fn should_offer_terminal_setup(terminal: Option<&str>, platform: &str) -> bool {
    matches!((platform, terminal), ("darwin", Some("Apple_Terminal")))
        || matches!(
            terminal,
            Some("vscode" | "cursor" | "windsurf" | "alacritty" | "zed")
        )
}

fn unsupported_terminal_message(terminal_name: &str, platform: &str) -> String {
    let platform_terminals = match platform {
        "darwin" => "   * macOS: Apple Terminal\n",
        "win32" => "   * Windows: Windows Terminal\n",
        _ => "",
    };
    format!(
        "Terminal setup cannot be run from {terminal_name}.\n\nThis command configures a convenient Shift+Enter shortcut for multi-line prompts.\nNote: You can already use backslash (\\\\) + return to add newlines.\n\nTo set up the shortcut (optional):\n1. Exit tmux/screen temporarily\n2. Run /terminal-setup directly in one of these terminals:\n{platform_terminals}   * IDE: VSCode, Cursor, Windsurf, Zed\n   * Other: Alacritty\n3. Return to tmux/screen - settings will persist\n\nNote: iTerm2, WezTerm, Ghostty, Kitty, and Warp support Shift+Enter natively."
    )
}

fn install_terminal_binding(
    terminal: Option<&str>,
    env_values: &BTreeMap<String, String>,
    user_settings_path: Option<&Path>,
) -> Result<Option<String>, String> {
    match terminal {
        Some("Apple_Terminal") => {
            if !cfg!(target_os = "macos") {
                return Err(t("cli.terminalSetup.appleRequiresMacos"));
            }
            let settings_path =
                user_settings_path.ok_or_else(|| t("cli.terminalSetup.appleNeedsSettingsPath"))?;
            install_apple_terminal_binding(env_values, settings_path).map(Some)
        }
        Some("vscode") => install_vscode_like_keybinding("VSCode", env_values).map(Some),
        Some("cursor") => install_vscode_like_keybinding("Cursor", env_values).map(Some),
        Some("windsurf") => install_vscode_like_keybinding("Windsurf", env_values).map(Some),
        Some("alacritty") => install_alacritty_keybinding(env_values).map(Some),
        Some("zed") => install_zed_keybinding(env_values).map(Some),
        _ => Ok(None),
    }
}

fn install_apple_terminal_binding(
    env_values: &BTreeMap<String, String>,
    settings_path: &Path,
) -> Result<String, String> {
    if !cfg!(target_os = "macos") {
        return Err(t("cli.terminalSetup.appleRequiresMacos"));
    }
    let plist_path = home_dir(env_values)?
        .join("Library")
        .join("Preferences")
        .join("com.apple.Terminal.plist");
    let backup_path = PathBuf::from(format!("{}.bak", plist_path.display()));

    run_fixed_command(
        "defaults",
        &[
            "export".to_string(),
            "com.apple.Terminal".to_string(),
            plist_path.display().to_string(),
        ],
    )?;
    if !plist_path.is_file() {
        return Err(t_with_params(
            "cli.terminalSetup.prefsExportMissing",
            &[("path", plist_path.display().to_string().as_str())],
        ));
    }
    run_fixed_command(
        "defaults",
        &[
            "export".to_string(),
            "com.apple.Terminal".to_string(),
            backup_path.display().to_string(),
        ],
    )?;
    if !backup_path.is_file() {
        return Err(t_with_params(
            "cli.terminalSetup.backupExportMissing",
            &[("path", backup_path.display().to_string().as_str())],
        ));
    }
    mark_apple_terminal_setup_in_progress(settings_path, &backup_path)?;

    let install_result = (|| {
        let default_profile = read_apple_terminal_profile("Default Window Settings")?;
        let startup_profile = read_apple_terminal_profile("Startup Window Settings")?;
        configure_apple_terminal_profile(&plist_path, &default_profile)?;
        if startup_profile != default_profile {
            configure_apple_terminal_profile(&plist_path, &startup_profile)?;
        }
        let _ = run_fixed_command("killall", &["cfprefsd".to_string()]);
        Ok::<(), String>(())
    })();
    if let Err(install_error) = install_result {
        let restore_result = run_fixed_command(
            "defaults",
            &[
                "import".to_string(),
                "com.apple.Terminal".to_string(),
                backup_path.display().to_string(),
            ],
        );
        let _ = run_fixed_command("killall", &["cfprefsd".to_string()]);
        return match restore_result {
            Ok(_) => {
                mark_apple_terminal_setup_complete(settings_path)?;
                Err(t_with_params(
                    "cli.terminalSetup.configureFailedRestored",
                    &[
                        ("error", install_error.as_str()),
                        ("path", backup_path.display().to_string().as_str()),
                    ],
                ))
            }
            Err(restore_error) => Err(t_with_params(
                "cli.terminalSetup.configureFailedRestoreFailed",
                &[
                    ("error", install_error.as_str()),
                    ("restoreError", restore_error.as_str()),
                    ("path", backup_path.display().to_string().as_str()),
                ],
            )),
        };
    }

    if let Err(clear_error) = mark_apple_terminal_setup_complete(settings_path) {
        let restore_result = run_fixed_command(
            "defaults",
            &[
                "import".to_string(),
                "com.apple.Terminal".to_string(),
                backup_path.display().to_string(),
            ],
        );
        let _ = run_fixed_command("killall", &["cfprefsd".to_string()]);
        return Err(match restore_result {
            Ok(_) => t_with_params(
                "cli.terminalSetup.clearMarkerRestored",
                &[("error", clear_error.as_str())],
            ),
            Err(restore_error) => t_with_params(
                "cli.terminalSetup.clearMarkerRestoreFailed",
                &[
                    ("error", clear_error.as_str()),
                    ("restoreError", restore_error.as_str()),
                ],
            ),
        });
    }

    Ok(format!(
        "message=Configured Terminal.app settings:\n- Enabled Use Option as Meta key\n- Switched to visual bell\nOption+Enter will now enter a newline.\nrestart_hint=You must restart Terminal.app for changes to take effect.\nbackup_path={}",
        backup_path.display()
    ))
}

fn mark_apple_terminal_setup_in_progress(
    settings_path: &Path,
    backup_path: &Path,
) -> Result<(), String> {
    poem_config::commands::mutate_json_config_atomic(settings_path, |root| {
        root.insert(
            APPLE_TERMINAL_SETUP_IN_PROGRESS.to_string(),
            serde_json::Value::Bool(true),
        );
        root.insert(
            APPLE_TERMINAL_BACKUP_PATH.to_string(),
            serde_json::Value::String(backup_path.display().to_string()),
        );
        Ok(())
    })
    .map_err(|error| {
        t_with_params(
            "cli.terminalSetup.persistRecoveryMarkerFailed",
            &[("error", &error.to_string())],
        )
    })
}

fn mark_apple_terminal_setup_complete(settings_path: &Path) -> Result<(), String> {
    poem_config::commands::mutate_json_config_atomic(settings_path, |root| {
        root.insert(
            APPLE_TERMINAL_SETUP_IN_PROGRESS.to_string(),
            serde_json::Value::Bool(false),
        );
        Ok(())
    })
    .map_err(|error| {
        t_with_params(
            "cli.terminalSetup.clearRecoveryMarkerFailed",
            &[("error", &error.to_string())],
        )
    })
}

pub(crate) fn recover_interrupted_apple_terminal_setup(
    context: &CliContext,
) -> Result<AppleTerminalRecoveryStatus, String> {
    if !cfg!(target_os = "macos") {
        return Ok(AppleTerminalRecoveryStatus::NoBackup);
    }
    let Some(settings_path) = crate::settings_path::writable_user_settings_path(context) else {
        return Ok(AppleTerminalRecoveryStatus::NoBackup);
    };
    recover_interrupted_apple_terminal_setup_with(&settings_path, |program, args| {
        run_fixed_command(program, args)
    })
}

fn recover_interrupted_apple_terminal_setup_with(
    settings_path: &Path,
    mut run: impl FnMut(&str, &[String]) -> Result<String, String>,
) -> Result<AppleTerminalRecoveryStatus, String> {
    let value = if settings_path.is_file() {
        let source = fs::read_to_string(settings_path).map_err(|error| {
            format!(
                "failed to read Terminal.app recovery settings {}: {error}",
                settings_path.display()
            )
        })?;
        serde_json::from_str::<serde_json::Value>(&source).map_err(|error| {
            format!(
                "failed to parse Terminal.app recovery settings {}: {error}",
                settings_path.display()
            )
        })?
    } else {
        return Ok(AppleTerminalRecoveryStatus::NoBackup);
    };
    if value
        .get(APPLE_TERMINAL_SETUP_IN_PROGRESS)
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Ok(AppleTerminalRecoveryStatus::NoBackup);
    }
    let backup_path = value
        .get(APPLE_TERMINAL_BACKUP_PATH)
        .and_then(serde_json::Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    let Some(backup_path) = backup_path else {
        mark_apple_terminal_setup_complete(settings_path)?;
        return Ok(AppleTerminalRecoveryStatus::NoBackup);
    };
    if !backup_path.is_file() {
        mark_apple_terminal_setup_complete(settings_path)?;
        return Ok(AppleTerminalRecoveryStatus::NoBackup);
    }
    let restore_args = [
        "import".to_string(),
        "com.apple.Terminal".to_string(),
        backup_path.display().to_string(),
    ];
    if let Err(error) = run("defaults", &restore_args) {
        return Ok(AppleTerminalRecoveryStatus::Failed(backup_path, error));
    }
    let _ = run("killall", &["cfprefsd".to_string()]);
    mark_apple_terminal_setup_complete(settings_path)?;
    Ok(AppleTerminalRecoveryStatus::Restored(backup_path))
}

fn read_apple_terminal_profile(key: &str) -> Result<String, String> {
    let output = run_fixed_command(
        "defaults",
        &[
            "read".to_string(),
            "com.apple.Terminal".to_string(),
            key.to_string(),
        ],
    )?;
    let profile = output.trim();
    if profile.is_empty() {
        Err(t_with_params(
            "cli.terminalSetup.profileEmpty",
            &[("key", key)],
        ))
    } else if profile.contains(['\'', '\n', '\r']) {
        Err(t_with_params(
            "cli.terminalSetup.profileUnsupportedChars",
            &[("key", key)],
        ))
    } else {
        Ok(profile.to_string())
    }
}

fn configure_apple_terminal_profile(plist_path: &Path, profile: &str) -> Result<(), String> {
    set_apple_terminal_profile_bool(plist_path, profile, "useOptionAsMetaKey", true)?;
    set_apple_terminal_profile_bool(plist_path, profile, "Bell", false)
}

fn set_apple_terminal_profile_bool(
    plist_path: &Path,
    profile: &str,
    field: &str,
    value: bool,
) -> Result<(), String> {
    let value_text = value.to_string();
    let property = format!(":'Window Settings':'{profile}':{field}");
    let add = format!("Add {property} bool {value_text}");
    if run_fixed_command(
        "/usr/libexec/PlistBuddy",
        &["-c".to_string(), add, plist_path.display().to_string()],
    )
    .is_ok()
    {
        return Ok(());
    }
    let set = format!("Set {property} {value_text}");
    run_fixed_command(
        "/usr/libexec/PlistBuddy",
        &["-c".to_string(), set, plist_path.display().to_string()],
    )
    .map(|_| ())
}

fn run_fixed_command(program: &str, args: &[String]) -> Result<String, String> {
    let output = Command::new(program).args(args).output().map_err(|error| {
        t_with_params(
            "cli.terminalSetup.executeFailed",
            &[("program", program), ("error", &error.to_string())],
        )
    })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{program} exited with status {}: {}",
            output.status,
            stderr.trim()
        ))
    }
}

fn install_vscode_like_keybinding(
    editor: &'static str,
    env_values: &BTreeMap<String, String>,
) -> Result<String, String> {
    if is_vscode_remote_ssh(env_values) {
        return Ok(format!(
            "message=Cannot install keybindings from a remote {editor} session.\n\n{editor} keybindings must be installed on your local machine, not the remote server.\n\nTo install the Shift+Enter keybinding:\n1. Open {editor} on your local machine (not connected to remote)\n2. Open the Command Palette (Cmd/Ctrl+Shift+P) -> \"Preferences: Open Keyboard Shortcuts (JSON)\"\n3. Add this keybinding (the file must be a JSON array):\n\n[\n  {VSCODE_KEYBINDING_JSON}\n]"
        ));
    }

    let keybindings_path = vscode_like_keybindings_path(editor, env_values)?;
    let existed = keybindings_path.is_file();
    let content = if existed {
        fs::read_to_string(&keybindings_path).map_err(|error| {
            format!(
                "Failed to read {editor} terminal keybindings at {}: {error}",
                keybindings_path.display()
            )
        })?
    } else {
        "[]".to_string()
    };
    if content.contains("\"key\"")
        && content.contains("shift+enter")
        && content.contains("workbench.action.terminal.sendSequence")
        && content.contains("terminalFocus")
    {
        return Ok(format!(
            "message=Found existing {editor} terminal Shift+Enter key binding. Remove it to continue.\npath={}",
            keybindings_path.display()
        ));
    }
    if existed {
        backup_file(&keybindings_path)?;
    }
    let updated = append_json_array_item(&content, VSCODE_KEYBINDING_JSON);
    write_text(&keybindings_path, &updated)?;
    Ok(format!(
        "message=Installed {editor} terminal Shift+Enter key binding\npath={}",
        keybindings_path.display()
    ))
}

fn install_alacritty_keybinding(env_values: &BTreeMap<String, String>) -> Result<String, String> {
    let candidates = alacritty_config_paths(env_values)?;
    let (config_path, config_content, existed) = first_existing_or_default(&candidates)?;
    if existed
        && config_content.contains("mods = \"Shift\"")
        && config_content.contains("key = \"Return\"")
    {
        return Ok(format!(
            "message=Found existing Alacritty Shift+Enter key binding. Remove it to continue.\npath={}",
            config_path.display()
        ));
    }
    if existed {
        backup_file(&config_path)?;
    }
    let mut updated = config_content;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push('\n');
    updated.push_str(ALACRITTY_KEYBINDING);
    updated.push('\n');
    write_text(&config_path, &updated)?;
    Ok(format!(
        "message=Installed Alacritty Shift+Enter key binding\nrestart_hint=You may need to restart Alacritty for changes to take effect\npath={}",
        config_path.display()
    ))
}

fn install_zed_keybinding(env_values: &BTreeMap<String, String>) -> Result<String, String> {
    let keymap_path = zed_keymap_path(env_values)?;
    let existed = keymap_path.is_file();
    let content = if existed {
        fs::read_to_string(&keymap_path).map_err(|error| {
            format!(
                "Failed to read Zed keymap at {}: {error}",
                keymap_path.display()
            )
        })?
    } else {
        "[]".to_string()
    };
    if existed && content.contains("shift-enter") {
        return Ok(format!(
            "message=Found existing Zed Shift+Enter key binding. Remove it to continue.\npath={}",
            keymap_path.display()
        ));
    }
    if existed {
        backup_file(&keymap_path)?;
    }

    let mut keymap = serde_json::from_str::<serde_json::Value>(&content)
        .ok()
        .filter(|value| value.is_array())
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
    let Some(array) = keymap.as_array_mut() else {
        tracing::warn!(
            "{}",
            t_with_params(
                "cli.log.zedKeymapNotArray",
                &[("path", &keymap_path.display().to_string())]
            )
        );
        keymap = serde_json::Value::Array(Vec::new());
        let Some(array) = keymap.as_array_mut() else {
            return Err(t("cli.terminalSetup.zedKeymapArrayFailed"));
        };
        array.push(serde_json::json!({
            "context": "Terminal",
            "bindings": {
                "shift-enter": ["terminal::SendText", "\u{1b}\r"]
            }
        }));
        let updated = serde_json::to_string_pretty(&keymap).map_err(|error| {
            t_with_params(
                "cli.terminalSetup.zedSerializeFailed",
                &[("error", &error.to_string())],
            )
        })? + "\n";
        write_text(&keymap_path, &updated)?;
        return Ok(format!(
            "message=Zed keymap was not a valid array; recreated with Shift+Enter binding.\npath={}",
            keymap_path.display()
        ));
    };
    array.push(serde_json::json!({
        "context": "Terminal",
        "bindings": {
            "shift-enter": ["terminal::SendText", "\u{1b}\r"]
        }
    }));
    let updated = serde_json::to_string_pretty(&keymap).map_err(|error| {
        t_with_params(
            "cli.terminalSetup.zedSerializeFailed",
            &[("error", &error.to_string())],
        )
    })? + "\n";
    write_text(&keymap_path, &updated)?;
    Ok(format!(
        "message=Installed Zed Shift+Enter key binding\npath={}",
        keymap_path.display()
    ))
}

fn is_vscode_remote_ssh(env_values: &BTreeMap<String, String>) -> bool {
    let askpass = env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .map(String::as_str)
        .unwrap_or("");
    let path = env_values.get("PATH").map(String::as_str).unwrap_or("");
    [".vscode-server", ".cursor-server", ".windsurf-server"]
        .iter()
        .any(|needle| askpass.contains(needle) || path.contains(needle))
}

fn vscode_like_keybindings_path(
    editor: &str,
    env_values: &BTreeMap<String, String>,
) -> Result<PathBuf, String> {
    let editor_dir = if editor == "VSCode" { "Code" } else { editor };
    let home = home_dir(env_values)?;
    let platform = detect_platform(env_values);
    let user_dir = match platform.as_str() {
        "win32" => home
            .join("AppData")
            .join("Roaming")
            .join(editor_dir)
            .join("User"),
        "darwin" => home
            .join("Library")
            .join("Application Support")
            .join(editor_dir)
            .join("User"),
        _ => home.join(".config").join(editor_dir).join("User"),
    };
    Ok(user_dir.join("keybindings.json"))
}

fn alacritty_config_paths(env_values: &BTreeMap<String, String>) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    if let Some(xdg) = env_values
        .get("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
    {
        paths.push(PathBuf::from(xdg).join("alacritty").join("alacritty.toml"));
    } else {
        paths.push(
            home_dir(env_values)?
                .join(".config")
                .join("alacritty")
                .join("alacritty.toml"),
        );
    }
    if detect_platform(env_values) == "win32"
        && let Some(appdata) = env_values.get("APPDATA").filter(|value| !value.is_empty())
    {
        paths.push(
            PathBuf::from(appdata)
                .join("alacritty")
                .join("alacritty.toml"),
        );
    }
    Ok(paths)
}

fn zed_keymap_path(env_values: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    Ok(home_dir(env_values)?
        .join(".config")
        .join("zed")
        .join("keymap.json"))
}

fn home_dir(env_values: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    env_values
        .get("HOME")
        .or_else(|| env_values.get("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| t("cli.terminalSetup.homeNotSet"))
}

fn first_existing_or_default(paths: &[PathBuf]) -> Result<(PathBuf, String, bool), String> {
    for path in paths {
        if path.is_file() {
            let content = fs::read_to_string(path).map_err(|error| {
                t_with_params(
                    "cli.terminalSetup.readFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                )
            })?;
            return Ok((path.clone(), content, true));
        }
    }
    paths
        .first()
        .cloned()
        .map(|path| (path, String::new(), false))
        .ok_or_else(|| t("cli.terminalSetup.noValidConfigPath"))
}

fn append_json_array_item(content: &str, item_json: &str) -> String {
    let trimmed = content.trim();
    if trimmed == "[]" || trimmed.is_empty() {
        return format!("[\n  {item_json}\n]\n");
    }
    if let Some(last_bracket) = content.rfind(']') {
        let before = &content[..last_bracket];
        let after = &content[last_bracket..];
        let needs_comma = before
            .trim_end()
            .chars()
            .rev()
            .find(|ch| !ch.is_whitespace())
            .is_some_and(|ch| ch != '[' && ch != ',');
        let comma = if needs_comma { "," } else { "" };
        return format!("{}{}\n  {}\n{}", before.trim_end(), comma, item_json, after);
    }
    format!("[\n  {item_json}\n]\n")
}

fn backup_file(path: &Path) -> Result<PathBuf, String> {
    let backup = path.with_extension(format!(
        "{}.{}.bak",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("backup"),
        backup_suffix()
    ));
    fs::copy(path, &backup).map_err(|error| {
        format!(
            "Error backing up existing config. path={} backup_path={} error={error}",
            path.display(),
            backup.display()
        )
    })?;
    Ok(backup)
}

fn backup_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{:08x}", (nanos & 0xffff_ffff) as u32)
}

fn write_text(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            t_with_params(
                "cli.terminalSetup.createDirFailed",
                &[
                    ("path", &parent.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
    }
    let mut file = fs::File::create(path).map_err(|error| {
        t_with_params(
            "cli.terminalSetup.openForWriteFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })?;
    file.write_all(content.as_bytes()).map_err(|error| {
        t_with_params(
            "cli.terminalSetup.writeFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    })
}

fn detect_terminal(env_values: &BTreeMap<String, String>) -> Option<String> {
    if env_values.contains_key("CURSOR_TRACE_ID") {
        return Some("cursor".to_string());
    }
    if env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .is_some_and(|value| value.contains("cursor"))
    {
        return Some("cursor".to_string());
    }
    if env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .is_some_and(|value| value.contains("windsurf"))
    {
        return Some("windsurf".to_string());
    }
    if env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .is_some_and(|value| value.contains("antigravity"))
    {
        return Some("antigravity".to_string());
    }
    if env_values
        .get("TERM")
        .is_some_and(|term| term == "xterm-ghostty")
    {
        return Some("ghostty".to_string());
    }
    if env_values
        .get("TERM")
        .is_some_and(|term| term.contains("kitty"))
    {
        return Some("kitty".to_string());
    }
    if let Some(term_program) = env_values.get("TERM_PROGRAM") {
        return Some(term_program.clone());
    }
    if env_values.contains_key("TMUX") {
        return Some("tmux".to_string());
    }
    if env_values.contains_key("STY") {
        return Some("screen".to_string());
    }
    if env_values.contains_key("KONSOLE_VERSION") {
        return Some("konsole".to_string());
    }
    if env_values.contains_key("GNOME_TERMINAL_SERVICE") {
        return Some("gnome-terminal".to_string());
    }
    if env_values.contains_key("XTERM_VERSION") {
        return Some("xterm".to_string());
    }
    if env_values.contains_key("VTE_VERSION") {
        return Some("vte-based".to_string());
    }
    if env_values.contains_key("TERMINATOR_UUID") {
        return Some("terminator".to_string());
    }
    if env_values.contains_key("KITTY_WINDOW_ID") {
        return Some("kitty".to_string());
    }
    if env_values.contains_key("ALACRITTY_LOG") {
        return Some("alacritty".to_string());
    }
    if env_values.contains_key("TILIX_ID") {
        return Some("tilix".to_string());
    }
    if env_values.contains_key("WT_SESSION") {
        return Some("windows-terminal".to_string());
    }
    if env_values
        .get("SESSIONNAME")
        .is_some_and(|_| env_values.get("TERM").is_some_and(|term| term == "cygwin"))
    {
        return Some("cygwin".to_string());
    }
    if let Some(msystem) = env_values.get("MSYSTEM") {
        return Some(msystem.to_ascii_lowercase());
    }
    if let Some(term) = env_values.get("TERM") {
        if term.contains("alacritty") {
            return Some("alacritty".to_string());
        }
        if term.contains("rxvt") {
            return Some("rxvt".to_string());
        }
        if term.contains("termite") {
            return Some("termite".to_string());
        }
        return Some(term.clone());
    }
    None
}

fn detect_platform(env_values: &BTreeMap<String, String>) -> String {
    env_values
        .get("POEM_CODE_HOST_PLATFORM")
        .filter(|value| matches!(value.as_str(), "win32" | "darwin" | "linux"))
        .cloned()
        .unwrap_or_else(|| {
            if cfg!(target_os = "windows") {
                "win32".to_string()
            } else if cfg!(target_os = "macos") {
                "darwin".to_string()
            } else {
                "linux".to_string()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::{
        APPLE_TERMINAL_SETUP_IN_PROGRESS, AppleTerminalRecoveryStatus,
        mark_apple_terminal_setup_in_progress, recover_interrupted_apple_terminal_setup_with,
        render_terminal_setup_from_env_values,
    };
    use crate::CliContext;
    use poem_config::{ProjectConfig, ResolvedSettingSourceKind, ResolvedSettingsSource};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn temp_home(prefix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn context_with_user_settings(path: PathBuf) -> CliContext {
        let mut context = CliContext::snapshot();
        context
            .runtime_config
            .settings_sources
            .push(ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(path),
            ));
        context
    }

    #[test]
    fn interrupted_apple_terminal_setup_restores_and_clears_marker() {
        let root = temp_home("poem-cli-terminal-recovery");
        let settings = root.join("settings.json");
        let backup = root.join("com.apple.Terminal.plist.bak");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&backup, "plist backup").unwrap();
        mark_apple_terminal_setup_in_progress(&settings, &backup).unwrap();
        let mut calls = Vec::new();

        let status = recover_interrupted_apple_terminal_setup_with(&settings, |program, args| {
            calls.push((program.to_string(), args.to_vec()));
            Ok(String::new())
        })
        .unwrap();

        assert_eq!(
            status,
            AppleTerminalRecoveryStatus::Restored(backup.clone())
        );
        assert_eq!(calls[0].0, "defaults");
        assert_eq!(calls[0].1[0], "import");
        assert_eq!(calls[0].1[2], backup.display().to_string());
        assert_eq!(calls[1].0, "killall");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved[APPLE_TERMINAL_SETUP_IN_PROGRESS], false);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn failed_apple_terminal_recovery_keeps_marker_for_retry() {
        let root = temp_home("poem-cli-terminal-recovery-failed");
        let settings = root.join("settings.json");
        let backup = root.join("com.apple.Terminal.plist.bak");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&backup, "plist backup").unwrap();
        mark_apple_terminal_setup_in_progress(&settings, &backup).unwrap();

        let status = recover_interrupted_apple_terminal_setup_with(&settings, |_program, _args| {
            Err("restore denied".to_string())
        })
        .unwrap();

        assert_eq!(
            status,
            AppleTerminalRecoveryStatus::Failed(backup, "restore denied".to_string())
        );
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved[APPLE_TERMINAL_SETUP_IN_PROGRESS], true);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn missing_apple_terminal_backup_clears_stale_marker() {
        let root = temp_home("poem-cli-terminal-recovery-missing");
        let settings = root.join("settings.json");
        let backup = root.join("missing.plist.bak");
        mark_apple_terminal_setup_in_progress(&settings, &backup).unwrap();

        let status = recover_interrupted_apple_terminal_setup_with(&settings, |_program, _args| {
            panic!("restore command must not run")
        })
        .unwrap();

        assert_eq!(status, AppleTerminalRecoveryStatus::NoBackup);
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved[APPLE_TERMINAL_SETUP_IN_PROGRESS], false);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn terminal_setup_native_terminal_returns_legacy_noop_success() {
        let context = CliContext::snapshot();
        let output = render_terminal_setup_from_env_values(
            &context,
            &env(&[("TERM", "xterm-ghostty")]),
            None,
        )
        .unwrap();

        assert!(output.contains("terminal=ghostty"));
        assert!(output.contains("result=no-configuration-needed"));
        assert!(output.contains("Shift+Enter is natively supported in Ghostty"));
        assert!(output.contains("No configuration needed"));
    }

    #[test]
    fn terminal_setup_unsupported_terminal_returns_legacy_guidance() {
        let context = CliContext::snapshot();
        let output = render_terminal_setup_from_env_values(
            &context,
            &env(&[
                ("TERM", "xterm-256color"),
                ("POEM_CODE_HOST_PLATFORM", "darwin"),
            ]),
            None,
        )
        .unwrap();

        assert!(output.contains("terminal=xterm-256color"));
        assert!(output.contains("result=unsupported-terminal-guidance"));
        assert!(output.contains("Terminal setup cannot be run from xterm-256color"));
        assert!(output.contains("* macOS: Apple Terminal"));
        assert!(output.contains("* IDE: VSCode, Cursor, Windsurf, Zed"));
    }

    #[test]
    fn terminal_setup_vscode_writes_keybinding_like_ts() {
        let home = temp_home("poem-cli-terminal-vscode");
        let user_settings_path = home.join(".poem").join("settings.json");
        let context = context_with_user_settings(user_settings_path.clone());
        let output = render_terminal_setup_from_env_values(
            &context,
            &env(&[
                ("TERM_PROGRAM", "vscode"),
                ("HOME", home.to_str().unwrap()),
                ("POEM_CODE_HOST_PLATFORM", "linux"),
            ]),
            Some("terminalSetup"),
        )
        .unwrap();

        let keybindings_path = home
            .join(".config")
            .join("Code")
            .join("User")
            .join("keybindings.json");
        let keybindings = std::fs::read_to_string(&keybindings_path).unwrap();
        assert!(output.contains("alias=terminalSetup"));
        assert!(output.contains("result=installed"));
        assert!(output.contains("Installed VSCode terminal Shift+Enter key binding"));
        assert!(keybindings.contains("\"key\": \"shift+enter\""));
        assert!(keybindings.contains("workbench.action.terminal.sendSequence"));
        assert!(keybindings.contains("\\u001b\\r"));
        let user_settings: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&user_settings_path).unwrap()).unwrap();
        assert_eq!(user_settings["shiftEnterKeyBindingInstalled"], true);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn terminal_setup_vscode_remote_ssh_returns_ts_guidance_without_writing() {
        let home = temp_home("poem-cli-terminal-vscode-remote");
        let user_settings_path = home.join(".poem").join("settings.json");
        std::fs::create_dir_all(user_settings_path.parent().unwrap()).unwrap();
        std::fs::write(&user_settings_path, "{}").unwrap();
        let context = context_with_user_settings(user_settings_path);
        let output = render_terminal_setup_from_env_values(
            &context,
            &env(&[
                ("TERM_PROGRAM", "vscode"),
                ("HOME", home.to_str().unwrap()),
                ("PATH", "/tmp/.vscode-server/bin"),
                ("POEM_CODE_HOST_PLATFORM", "linux"),
            ]),
            None,
        )
        .unwrap();

        assert!(output.contains("result=installed"));
        assert!(output.contains("Cannot install keybindings from a remote VSCode session"));
        assert!(!home.join(".config").join("Code").exists());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn terminal_setup_alacritty_appends_binding_and_backs_up_existing_config() {
        let home = temp_home("poem-cli-terminal-alacritty");
        let config_path = home
            .join(".config")
            .join("alacritty")
            .join("alacritty.toml");
        let user_settings_path = home.join(".poem").join("settings.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(&config_path, "[window]\ntitle = \"Poem\"\n").unwrap();
        let context = context_with_user_settings(user_settings_path);

        let output = render_terminal_setup_from_env_values(
            &context,
            &env(&[
                ("TERM", "alacritty"),
                ("HOME", home.to_str().unwrap()),
                ("POEM_CODE_HOST_PLATFORM", "linux"),
            ]),
            None,
        )
        .unwrap();

        let config = std::fs::read_to_string(&config_path).unwrap();
        let backup_count = std::fs::read_dir(config_path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".bak"))
            .count();
        assert!(output.contains("Installed Alacritty Shift+Enter key binding"));
        assert!(config.contains("[window]"));
        assert!(config.contains("[[keyboard.bindings]]"));
        assert!(config.contains("mods = \"Shift\""));
        assert_eq!(backup_count, 1);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn terminal_setup_zed_writes_terminal_keymap_entry() {
        let home = temp_home("poem-cli-terminal-zed");
        // 直接注入设置路径，以便此测试永远不会修改进程全局环境变量
        // （这会与不相关的 CLI 测试竞争）。
        let context = context_with_user_settings(home.join(".poem").join("settings.json"));

        let output = render_terminal_setup_from_env_values(
            &context,
            &env(&[("TERM_PROGRAM", "zed"), ("HOME", home.to_str().unwrap())]),
            None,
        )
        .unwrap();

        let keymap_path = home.join(".config").join("zed").join("keymap.json");
        let keymap = std::fs::read_to_string(&keymap_path).unwrap();
        assert!(output.contains("Installed Zed Shift+Enter key binding"));
        assert!(keymap.contains("\"context\": \"Terminal\""));
        assert!(keymap.contains("\"shift-enter\""));
        assert!(keymap.contains("terminal::SendText"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn terminal_setup_apple_terminal_requires_macos_runtime() {
        let context = CliContext::snapshot();
        let error = render_terminal_setup_from_env_values(
            &context,
            &env(&[
                ("TERM_PROGRAM", "Apple_Terminal"),
                ("POEM_CODE_HOST_PLATFORM", "darwin"),
            ]),
            None,
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("Apple Terminal setup requires a macOS runtime"));
    }
}
