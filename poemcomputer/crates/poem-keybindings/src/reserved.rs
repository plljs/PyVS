//! 保留快捷键与归一化规则。

/// 保留快捷键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservedShortcut {
    pub key: &'static str,
    pub reason: &'static str,
    pub severity: &'static str,
}

/// 不允许重绑定的硬编码快捷键。
pub const NON_REBINDABLE: &[ReservedShortcut] = &[
    ReservedShortcut {
        key: "ctrl+c",
        reason: "Cannot be rebound - used for interrupt/exit (hardcoded)",
        severity: "error",
    },
    ReservedShortcut {
        key: "ctrl+d",
        reason: "Cannot be rebound - used for exit (hardcoded)",
        severity: "error",
    },
    ReservedShortcut {
        key: "ctrl+m",
        reason: "Cannot be rebound - identical to Enter in terminals (both send CR)",
        severity: "error",
    },
];

/// 终端通常会截获的控制快捷键。
pub const TERMINAL_RESERVED: &[ReservedShortcut] = &[
    ReservedShortcut {
        key: "ctrl+z",
        reason: "Unix process suspend (SIGTSTP)",
        severity: "warning",
    },
    ReservedShortcut {
        key: "ctrl+\\",
        reason: "Terminal quit signal (SIGQUIT)",
        severity: "error",
    },
];

/// macOS 系统级保留快捷键。
pub const MACOS_RESERVED: &[ReservedShortcut] = &[
    ReservedShortcut {
        key: "cmd+c",
        reason: "macOS system copy",
        severity: "error",
    },
    ReservedShortcut {
        key: "cmd+v",
        reason: "macOS system paste",
        severity: "error",
    },
    ReservedShortcut {
        key: "cmd+x",
        reason: "macOS system cut",
        severity: "error",
    },
    ReservedShortcut {
        key: "cmd+q",
        reason: "macOS quit application",
        severity: "error",
    },
    ReservedShortcut {
        key: "cmd+w",
        reason: "macOS close window/tab",
        severity: "error",
    },
    ReservedShortcut {
        key: "cmd+tab",
        reason: "macOS app switcher",
        severity: "error",
    },
    ReservedShortcut {
        key: "cmd+space",
        reason: "macOS Spotlight",
        severity: "error",
    },
];

/// 返回指定平台的保留快捷键。
pub fn reserved_shortcuts(platform: &str) -> Vec<ReservedShortcut> {
    let mut shortcuts = Vec::new();
    shortcuts.extend_from_slice(NON_REBINDABLE);
    shortcuts.extend_from_slice(TERMINAL_RESERVED);
    if platform.eq_ignore_ascii_case("macos") || platform.eq_ignore_ascii_case("darwin") {
        shortcuts.extend_from_slice(MACOS_RESERVED);
    }
    shortcuts
}

/// 归一化快捷键用于比较。支持和弦逐步归一化，避免把 `ctrl+x ctrl+b` 折叠成最后一步。
pub fn normalize_key_for_comparison(key: &str) -> String {
    key.split_whitespace()
        .map(normalize_step)
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_step(step: &str) -> String {
    let mut modifiers = Vec::new();
    let mut main_key = String::new();

    for part in step.split('+') {
        let lower = part.trim().to_ascii_lowercase();
        match lower.as_str() {
            "control" | "ctrl" => modifiers.push("ctrl"),
            "option" | "opt" | "alt" => modifiers.push("alt"),
            "command" | "cmd" => modifiers.push("cmd"),
            "meta" => modifiers.push("meta"),
            "shift" => modifiers.push("shift"),
            "" => {}
            other => main_key = other.to_string(),
        }
    }

    modifiers.sort_unstable();
    modifiers.dedup();
    let mut parts = modifiers
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    parts.push(main_key);
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_modifier_order_and_aliases() {
        assert_eq!(
            normalize_key_for_comparison("Shift+Control+K"),
            "ctrl+shift+k"
        );
        assert_eq!(normalize_key_for_comparison("option+cmd+p"), "alt+cmd+p");
    }

    #[test]
    fn normalizes_chords_per_step() {
        assert_eq!(
            normalize_key_for_comparison("ctrl+x ctrl+b"),
            "ctrl+x ctrl+b"
        );
    }

    #[test]
    fn platform_reserved_includes_macos() {
        let linux = reserved_shortcuts("linux");
        assert!(!linux.iter().any(|item| item.key == "cmd+q"));
        let macos = reserved_shortcuts("macos");
        assert!(macos.iter().any(|item| item.key == "cmd+q"));
    }
}
