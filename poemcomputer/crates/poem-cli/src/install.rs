use crate::{CliContext, CliError};

/// Render the legacy top-level `install` command boundary.
///
/// TS 命令仅由 `cli.tsx` 使用，而不是斜杠命令。它运行原生安装程序、设置启动器/外壳集成、
/// 清理旧的 npm 安装和外壳别名，可选地持久化 `autoUpdatesChannel`，然后在渲染 React 状态界面
/// 后退出。Rust 不得报告成功
/// native install without that installer/runtime.
pub fn render_install(context: &CliContext, args: &[String]) -> Result<String, CliError> {
    let force = args.iter().any(|arg| arg == "--force");
    let target = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .map(String::as_str);
    let configured_channel = context
        .config
        .get("autoUpdatesChannel")
        .map(String::as_str)
        .unwrap_or("latest");
    let channel_or_version = target.unwrap_or(configured_channel);
    let would_persist_channel = matches!(target, Some("latest" | "stable"));

    let mut lines = vec![
        "install".to_string(),
        "legacy_type=local-jsx".to_string(),
        "slash_command=false".to_string(),
        format!("force={force}"),
        format!("target={}", target.unwrap_or("<none>")),
        format!("channel_or_version={channel_or_version}"),
        format!("autoUpdatesChannel_current={configured_channel}"),
        format!("autoUpdatesChannel_would_persist={would_persist_channel}"),
        "state_sequence=checking,installing,setting-up,set-up,success|error".to_string(),
        "requires=installLatest,checkInstall,cleanupNpmInstallations,cleanupShellAliases,React render,onDone timeout".to_string(),
        "config_persisted=false".to_string(),
        "native_install_started=false".to_string(),
        "npm_cleanup_started=false".to_string(),
        "shell_alias_cleanup_started=false".to_string(),
        "analytics_event=tengu_poemai_install_command".to_string(),
        "result=fail-closed".to_string(),
        format!("reason={}", poem_i18n::t("cli.install.reason")),
    ];
    if !args.is_empty() {
        lines.push(format!("args={}", args.join(" ")));
    }

    Err(CliError::Config {
        reason: lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::render_install;
    use crate::CliContext;

    #[test]
    fn install_models_cli_only_native_installer_without_fake_success() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("autoUpdatesChannel".to_string(), "stable".to_string());

        let message = render_install(&context, &["--force".to_string(), "latest".to_string()])
            .unwrap_err()
            .to_string();

        assert!(message.contains("install"));
        assert!(message.contains("slash_command=false"));
        assert!(message.contains("force=true"));
        assert!(message.contains("target=latest"));
        assert!(message.contains("channel_or_version=latest"));
        assert!(message.contains("autoUpdatesChannel_would_persist=true"));
        assert!(message.contains("requires=installLatest,checkInstall"));
        assert!(message.contains("native_install_started=false"));
        assert!(message.contains("config_persisted=false"));
        assert!(message.contains("result=fail-closed"));
    }
}
