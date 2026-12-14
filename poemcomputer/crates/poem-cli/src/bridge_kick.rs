use crate::{CliContext, CliError};

const USAGE: &str =
    "bridge-kick <close|poll|register|reconnect-session|heartbeat|reconnect|status>";

/// Render the internal legacy `/bridge-kick` debug command boundary.
///
/// TS 将此命令保留在 `INTERNAL_ONLY_COMMANDS` 中，仅对 `USER_TYPE=ant` 启用，
/// 要求已注册桥接调试句柄，并手动注入远程控制失败状态。Rust 不得自行创建调试句柄
/// or mutate bridge state without that live runtime.
pub fn render_bridge_kick(context: &CliContext, args: &[String]) -> Result<String, CliError> {
    let enabled = is_ant_user(context);
    let subcommand = args.first().map(String::as_str).unwrap_or("status");
    let effect = bridge_kick_effect(subcommand, args);

    let mut lines = vec![
        "bridge-kick".to_string(),
        "legacy_type=local".to_string(),
        "internal_only=true".to_string(),
        "supportsNonInteractive=false".to_string(),
        format!("enabled={enabled}"),
        format!("subcommand={subcommand}"),
        format!("usage={USAGE}"),
        "debug_handle_registered=false".to_string(),
        "bridge_fault_injected=false".to_string(),
        "bridge_poll_woken=false".to_string(),
        "reconnect_forced=false".to_string(),
        effect,
    ];
    if !args.is_empty() {
        lines.push(format!("args={}", args.join(" ")));
    }
    if !enabled {
        lines.push("result=disabled".to_string());
        lines.push("reason=legacy bridge-kick is enabled only when USER_TYPE=ant".to_string());
    } else {
        lines.push("result=fail-closed".to_string());
        lines.push("reason=legacy bridge-kick requires getBridgeDebugHandle() from a live Remote Control bridge; Rust CLI will not fabricate ws_closed, poll/register/heartbeat faults, reconnect-session errors, forced reconnects, or bridge state descriptions without that runtime".to_string());
    }

    Err(CliError::Config {
        reason: lines.join("\n"),
    })
}

fn is_ant_user(context: &CliContext) -> bool {
    context.config.get("userType").map(String::as_str) == Some("ant")
        || std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
}

fn bridge_kick_effect(subcommand: &str, args: &[String]) -> String {
    match subcommand {
        "close" => format!(
            "legacy_effect=fireClose({})",
            args.get(1).map(String::as_str).unwrap_or("<code>")
        ),
        "poll" if args.get(1).map(String::as_str) == Some("transient") => {
            "legacy_effect=inject transient pollForWork fault and wake poll loop".to_string()
        }
        "poll" => format!(
            "legacy_effect=inject fatal pollForWork BridgeFatalError({}, {}) and wake poll loop",
            args.get(1).map(String::as_str).unwrap_or("<status>"),
            args.get(2).map(String::as_str).unwrap_or("<type>")
        ),
        "register" if args.get(1).map(String::as_str) == Some("fatal") => {
            "legacy_effect=inject registerBridgeEnvironment 403 permission_error".to_string()
        }
        "register" => format!(
            "legacy_effect=inject registerBridgeEnvironment transient fault count={}",
            args.get(2).map(String::as_str).unwrap_or("1")
        ),
        "reconnect-session" => {
            "legacy_effect=inject next 2 reconnectSession calls as 404 not_found_error".to_string()
        }
        "heartbeat" => format!(
            "legacy_effect=inject heartbeatWork fatal status={}",
            args.get(1).map(String::as_str).unwrap_or("401")
        ),
        "reconnect" => "legacy_effect=force reconnectEnvironmentWithSession directly".to_string(),
        "status" => "legacy_effect=describe bridge debug handle state".to_string(),
        _ => "legacy_effect=usage".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::render_bridge_kick;
    use crate::CliContext;

    #[test]
    fn bridge_kick_disabled_for_non_ant_without_fake_debug_handle() {
        let context = CliContext::snapshot();

        let message = render_bridge_kick(&context, &["poll".to_string(), "404".to_string()])
            .unwrap_err()
            .to_string();

        assert!(message.contains("bridge-kick"));
        assert!(message.contains("internal_only=true"));
        assert!(message.contains("enabled=false"));
        assert!(message.contains("debug_handle_registered=false"));
        assert!(message.contains("bridge_fault_injected=false"));
        assert!(message.contains("result=disabled"));
    }

    #[test]
    fn bridge_kick_ant_still_requires_live_debug_runtime() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("userType".to_string(), "ant".to_string());

        let message = render_bridge_kick(
            &context,
            &["register".to_string(), "fail".to_string(), "3".to_string()],
        )
        .unwrap_err()
        .to_string();

        assert!(message.contains("enabled=true"));
        assert!(
            message
                .contains("legacy_effect=inject registerBridgeEnvironment transient fault count=3")
        );
        assert!(message.contains("bridge_fault_injected=false"));
        assert!(message.contains("result=fail-closed"));
        assert!(message.contains("getBridgeDebugHandle()"));
    }
}
