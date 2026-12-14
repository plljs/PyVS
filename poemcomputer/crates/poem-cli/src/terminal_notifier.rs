//! 终端通知通道实现。
//!
//! 旧版 TS `services/notifier.ts` 通过终端协议发送通知，
//! 而非操作系统 toast API：iTerm2 OSC 9、Kitty OSC 99、Ghostty OSC 777 或原始 BEL。
//! 本模块生成 TUI 必须使用的精确字节序列，
//! 写入终端并报告实际使用的方法。

use std::io::Write;

const ESC: &str = "\x1b";
const BEL: &str = "\x07";
const ST: &str = "\x1b\\";
const DEFAULT_TITLE: &str = "Poem Code";

/// 来自 TS `NotificationOptions` 的通知选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalNotificationOptions {
    pub message: String,
    pub title: Option<String>,
    pub notification_type: String,
}

impl TerminalNotificationOptions {
    pub fn new(message: impl Into<String>, notification_type: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            title: None,
            notification_type: notification_type.into(),
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
}

/// 用于方法选择和多路复用器封装的终端环境。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TerminalNotificationEnv {
    pub terminal: Option<String>,
    pub tmux: bool,
    pub screen: bool,
    pub apple_terminal_bell_disabled: bool,
}

/// 向终端通道发送的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalNotificationSend {
    pub method_used: String,
    pub bytes: String,
}

/// 真实终端通知写入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalNotificationDelivery {
    pub method_used: String,
    pub bytes_written: usize,
}

/// 为配置的通道生成终端通知字节。
pub fn send_terminal_notification(
    channel: &str,
    opts: &TerminalNotificationOptions,
    env: &TerminalNotificationEnv,
) -> TerminalNotificationSend {
    let title = opts.title.as_deref().unwrap_or(DEFAULT_TITLE);
    match channel {
        "auto" => send_auto(opts, title, env),
        "iterm2" => TerminalNotificationSend {
            method_used: "iterm2".to_string(),
            bytes: notify_iterm2(opts, env),
        },
        "iterm2_with_bell" => TerminalNotificationSend {
            method_used: "iterm2_with_bell".to_string(),
            bytes: format!("{}{}", notify_iterm2(opts, env), BEL),
        },
        "kitty" => TerminalNotificationSend {
            method_used: "kitty".to_string(),
            bytes: notify_kitty(opts, title, 0, env),
        },
        "ghostty" => TerminalNotificationSend {
            method_used: "ghostty".to_string(),
            bytes: notify_ghostty(opts, title, env),
        },
        "terminal_bell" => TerminalNotificationSend {
            method_used: "terminal_bell".to_string(),
            bytes: BEL.to_string(),
        },
        "notifications_disabled" => TerminalNotificationSend {
            method_used: "disabled".to_string(),
            bytes: String::new(),
        },
        _ => TerminalNotificationSend {
            method_used: "none".to_string(),
            bytes: String::new(),
        },
    }
}

/// 通过写入生成的协议字节发送终端通知。
///
/// 这对应旧版 TS 的 `sendToChannel`：没有
/// 终端字节的通知通道会返回选定方法而不写入；任何
/// 写入器错误都会报告为 `method_used=error`，而不是伪造成功。
pub fn write_terminal_notification<W: Write>(
    writer: &mut W,
    channel: &str,
    opts: &TerminalNotificationOptions,
    env: &TerminalNotificationEnv,
) -> TerminalNotificationDelivery {
    let planned = send_terminal_notification(channel, opts, env);
    if planned.bytes.is_empty() {
        return TerminalNotificationDelivery {
            method_used: planned.method_used,
            bytes_written: 0,
        };
    }
    match writer.write_all(planned.bytes.as_bytes()) {
        Ok(()) => TerminalNotificationDelivery {
            method_used: planned.method_used,
            bytes_written: planned.bytes.len(),
        },
        Err(_) => TerminalNotificationDelivery {
            method_used: "error".to_string(),
            bytes_written: 0,
        },
    }
}

fn send_auto(
    opts: &TerminalNotificationOptions,
    title: &str,
    env: &TerminalNotificationEnv,
) -> TerminalNotificationSend {
    match env.terminal.as_deref() {
        Some("Apple_Terminal") if env.apple_terminal_bell_disabled => TerminalNotificationSend {
            method_used: "terminal_bell".to_string(),
            bytes: BEL.to_string(),
        },
        Some("Apple_Terminal") => TerminalNotificationSend {
            method_used: "no_method_available".to_string(),
            bytes: String::new(),
        },
        Some("iTerm.app") => TerminalNotificationSend {
            method_used: "iterm2".to_string(),
            bytes: notify_iterm2(opts, env),
        },
        Some("kitty") => TerminalNotificationSend {
            method_used: "kitty".to_string(),
            bytes: notify_kitty(opts, title, 0, env),
        },
        Some("ghostty") => TerminalNotificationSend {
            method_used: "ghostty".to_string(),
            bytes: notify_ghostty(opts, title, env),
        },
        _ => TerminalNotificationSend {
            method_used: "no_method_available".to_string(),
            bytes: String::new(),
        },
    }
}

fn notify_iterm2(opts: &TerminalNotificationOptions, env: &TerminalNotificationEnv) -> String {
    let display = if let Some(title) = &opts.title {
        format!("{title}:\n{}", opts.message)
    } else {
        opts.message.clone()
    };
    wrap_for_multiplexer(&osc(env, &["9", &format!("\n\n{display}")]), env)
}

fn notify_kitty(
    opts: &TerminalNotificationOptions,
    title: &str,
    id: u32,
    env: &TerminalNotificationEnv,
) -> String {
    [
        wrap_for_multiplexer(
            &osc(env, &["99", &format!("i={id}:d=0:p=title"), title]),
            env,
        ),
        wrap_for_multiplexer(
            &osc(env, &["99", &format!("i={id}:p=body"), &opts.message]),
            env,
        ),
        wrap_for_multiplexer(&osc(env, &["99", &format!("i={id}:d=1:a=focus"), ""]), env),
    ]
    .join("")
}

fn notify_ghostty(
    opts: &TerminalNotificationOptions,
    title: &str,
    env: &TerminalNotificationEnv,
) -> String {
    wrap_for_multiplexer(&osc(env, &["777", "notify", title, &opts.message]), env)
}

fn osc(env: &TerminalNotificationEnv, parts: &[&str]) -> String {
    let terminator = if env.terminal.as_deref() == Some("kitty") {
        ST
    } else {
        BEL
    };
    format!("{ESC}]{}{terminator}", parts.join(";"))
}

fn wrap_for_multiplexer(sequence: &str, env: &TerminalNotificationEnv) -> String {
    if env.tmux {
        return format!(
            "{ESC}Ptmux;{}{ST}",
            sequence.replace(ESC, &format!("{ESC}{ESC}"))
        );
    }
    if env.screen {
        return format!("{ESC}P{sequence}{ST}");
    }
    sequence.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("terminal write failed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn iterm2_notification_matches_legacy_osc9_shape() {
        let opts =
            TerminalNotificationOptions::new("Build finished", "task").with_title("Poem Code");
        let env = TerminalNotificationEnv {
            terminal: Some("iTerm.app".to_string()),
            ..TerminalNotificationEnv::default()
        };

        let sent = send_terminal_notification("iterm2", &opts, &env);

        assert_eq!(sent.method_used, "iterm2");
        assert_eq!(sent.bytes, "\x1b]9;\n\nPoem Code:\nBuild finished\x07");
    }

    #[test]
    fn kitty_notification_uses_st_terminator_and_three_messages() {
        let opts = TerminalNotificationOptions::new("Done", "task");
        let env = TerminalNotificationEnv {
            terminal: Some("kitty".to_string()),
            ..TerminalNotificationEnv::default()
        };

        let sent = send_terminal_notification("kitty", &opts, &env);

        assert_eq!(sent.method_used, "kitty");
        assert!(
            sent.bytes
                .contains("\x1b]99;i=0:d=0:p=title;Poem Code\x1b\\")
        );
        assert!(sent.bytes.contains("\x1b]99;i=0:p=body;Done\x1b\\"));
        assert!(sent.bytes.contains("\x1b]99;i=0:d=1:a=focus;\x1b\\"));
    }

    #[test]
    fn auto_channel_selects_ghostty_and_wraps_tmux() {
        let opts = TerminalNotificationOptions::new("Done", "task");
        let env = TerminalNotificationEnv {
            terminal: Some("ghostty".to_string()),
            tmux: true,
            ..TerminalNotificationEnv::default()
        };

        let sent = send_terminal_notification("auto", &opts, &env);

        assert_eq!(sent.method_used, "ghostty");
        assert!(sent.bytes.starts_with("\x1bPtmux;"));
        assert!(sent.bytes.contains("777;notify;Poem Code;Done"));
    }

    #[test]
    fn disabled_channel_writes_no_bytes() {
        let opts = TerminalNotificationOptions::new("Done", "task");
        let sent = send_terminal_notification(
            "notifications_disabled",
            &opts,
            &TerminalNotificationEnv::default(),
        );

        assert_eq!(sent.method_used, "disabled");
        assert!(sent.bytes.is_empty());
    }

    #[test]
    fn write_terminal_notification_writes_real_bytes() {
        let opts = TerminalNotificationOptions::new("Done", "task");
        let env = TerminalNotificationEnv {
            terminal: Some("ghostty".to_string()),
            ..TerminalNotificationEnv::default()
        };
        let mut buffer = Vec::new();

        let delivered = write_terminal_notification(&mut buffer, "ghostty", &opts, &env);

        assert_eq!(delivered.method_used, "ghostty");
        assert_eq!(delivered.bytes_written, buffer.len());
        assert_eq!(
            String::from_utf8(buffer).unwrap(),
            "\x1b]777;notify;Poem Code;Done\x07"
        );
    }

    #[test]
    fn write_terminal_notification_reports_writer_failure_as_error() {
        let opts = TerminalNotificationOptions::new("Done", "task");
        let env = TerminalNotificationEnv {
            terminal: Some("iTerm.app".to_string()),
            ..TerminalNotificationEnv::default()
        };
        let mut writer = FailingWriter;

        let delivered = write_terminal_notification(&mut writer, "iterm2", &opts, &env);

        assert_eq!(delivered.method_used, "error");
        assert_eq!(delivered.bytes_written, 0);
    }
}
