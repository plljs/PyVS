//! Runtime color theme overrides for PoemAI TUI.
//!
//! The theme file is optional. When it is missing or invalid, the renderer keeps
//! the built-in color mapping.

use crate::core::Color;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

static UI_COLOR_THEME: OnceLock<RwLock<UiColorTheme>> = OnceLock::new();

/// Runtime UI color theme.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiColorTheme {
    foreground: BTreeMap<Color, Color>,
    background: BTreeMap<Color, Color>,
}

#[derive(Debug, Deserialize)]
struct RawUiColorTheme {
    #[serde(default)]
    colors: BTreeMap<String, String>,
    #[serde(default)]
    foreground: BTreeMap<String, String>,
    #[serde(default)]
    background: BTreeMap<String, String>,
    #[serde(default)]
    semantic: BTreeMap<String, String>,
    #[serde(default)]
    ansi: BTreeMap<String, String>,
    #[serde(default)]
    brand: BTreeMap<String, String>,
}

impl UiColorTheme {
    /// Parse a JSON color theme.
    pub fn from_json(source: &str) -> Result<Self, String> {
        let raw: RawUiColorTheme =
            serde_json::from_str(source).map_err(|error| error.to_string())?;
        let mut theme = UiColorTheme::default();

        for (key, value) in raw.colors {
            theme.set_foreground(&key, &value)?;
        }
        for (key, value) in raw.foreground {
            theme.set_foreground(&key, &value)?;
        }
        for (key, value) in raw.semantic {
            theme.set_foreground(&key, &value)?;
        }
        for (key, value) in raw.ansi {
            theme.set_foreground(&key, &value)?;
        }
        for (key, value) in raw.brand {
            theme.set_brand(&key, &value)?;
        }
        for (key, value) in raw.background {
            theme.set_background(&key, &value)?;
        }

        Ok(theme)
    }

    fn set_foreground(&mut self, key: &str, value: &str) -> Result<(), String> {
        let source = parse_color_key(key).ok_or_else(|| {
            poem_i18n::t_with_params("tui.text.0d128dfe2f86", &[("p0", &format!("{key}"))])
        })?;
        let target = parse_color_value(value).ok_or_else(|| {
            poem_i18n::t_with_params(
                "tui.text.217c234e7f27",
                &[("p0", &format!("{value}")), ("p1", &format!("{key}"))],
            )
        })?;
        self.foreground.insert(source, target);
        Ok(())
    }

    fn set_background(&mut self, key: &str, value: &str) -> Result<(), String> {
        let source = parse_color_key(key).ok_or_else(|| {
            poem_i18n::t_with_params("tui.text.0d128dfe2f86", &[("p0", &format!("{key}"))])
        })?;
        let target = parse_color_value(value).ok_or_else(|| {
            poem_i18n::t_with_params(
                "tui.text.217c234e7f27",
                &[("p0", &format!("{value}")), ("p1", &format!("{key}"))],
            )
        })?;
        self.background.insert(source, target);
        Ok(())
    }

    fn set_brand(&mut self, key: &str, value: &str) -> Result<(), String> {
        let source = parse_brand_color_key(key).or_else(|| parse_color_key(key));
        let source = source.ok_or_else(|| {
            poem_i18n::t_with_params("tui.text.34b89d41cbc8", &[("p0", &format!("{key}"))])
        })?;
        let target = parse_color_value(value).ok_or_else(|| {
            poem_i18n::t_with_params(
                "tui.text.217c234e7f27",
                &[("p0", &format!("{value}")), ("p1", &format!("{key}"))],
            )
        })?;
        self.foreground.insert(source, target);
        Ok(())
    }

    pub(crate) fn foreground_override(&self, color: Color) -> Option<Color> {
        self.foreground.get(&color).copied()
    }

    pub(crate) fn background_override(&self, color: Color) -> Option<Color> {
        self.background.get(&color).copied()
    }
}

/// Install a runtime color theme.
pub fn set_ui_color_theme(theme: UiColorTheme) {
    let lock = UI_COLOR_THEME.get_or_init(|| RwLock::new(UiColorTheme::default()));
    if let Ok(mut guard) = lock.write() {
        *guard = theme;
    }
}

/// Clear runtime color overrides.
pub fn clear_ui_color_theme() {
    set_ui_color_theme(UiColorTheme::default());
}

/// Load a runtime color theme from a JSON file. Missing files are treated as an
/// empty theme so callers can use this on every frame.
pub fn load_ui_color_theme_file(path: &Path) -> Result<(), String> {
    match std::fs::read_to_string(path) {
        Ok(source) => {
            let theme = UiColorTheme::from_json(&source)?;
            set_ui_color_theme(theme);
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            clear_ui_color_theme();
            Ok(())
        }
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) fn resolve_foreground_color(color: Color) -> Color {
    UI_COLOR_THEME
        .get()
        .and_then(|lock| lock.read().ok())
        .and_then(|theme| theme.foreground_override(color))
        .unwrap_or(color)
}

pub(crate) fn resolve_background_color(color: Color) -> Color {
    UI_COLOR_THEME
        .get()
        .and_then(|lock| lock.read().ok())
        .and_then(|theme| theme.background_override(color))
        .unwrap_or(color)
}

fn parse_color_key(value: &str) -> Option<Color> {
    parse_named_color(value)
}

fn parse_brand_color_key(value: &str) -> Option<Color> {
    let key = normalize_color_name(value);
    match key.as_str() {
        "border" | "frame" => Some(Color::AnsiBlue),
        "icontop" | "iconprimary" => Some(Color::AnsiCyanBright),
        "iconbottom" | "iconsecondary" => Some(Color::AnsiBlueBright),
        "title" | "name" | "product" => Some(Color::Text),
        "version" | "subtitle" | "description" => Some(Color::Dim),
        _ => None,
    }
}

fn parse_color_value(value: &str) -> Option<Color> {
    let trimmed = value.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    if let Some(rest) = trimmed.strip_prefix("ansi256:") {
        return rest.parse::<u8>().ok().map(Color::Ansi256);
    }
    if let Some(rest) = trimmed
        .strip_prefix("rgb(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let parts = rest
            .split(',')
            .map(str::trim)
            .map(str::parse::<u8>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if parts.len() == 3 {
            return Some(Color::Rgb(parts[0], parts[1], parts[2]));
        }
    }
    parse_named_color(trimmed)
}

fn parse_hex_color(value: &str) -> Option<Color> {
    if value.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&value[0..2], 16).ok()?;
    let g = u8::from_str_radix(&value[2..4], 16).ok()?;
    let b = u8::from_str_radix(&value[4..6], 16).ok()?;
    Some(Color::Hex(r, g, b))
}

fn parse_named_color(value: &str) -> Option<Color> {
    let key = normalize_color_name(value);
    match key.as_str() {
        "text" => Some(Color::Text),
        "dim" => Some(Color::Dim),
        "suggestion" | "accent" | "primary" => Some(Color::Suggestion),
        "warning" => Some(Color::Warning),
        "error" | "danger" => Some(Color::Error),
        "success" => Some(Color::Success),
        "inversetext" | "inverse" => Some(Color::InverseText),
        "black" | "ansiblack" => Some(Color::AnsiBlack),
        "red" | "ansired" => Some(Color::AnsiRed),
        "green" | "ansigreen" => Some(Color::AnsiGreen),
        "yellow" | "ansiyellow" => Some(Color::AnsiYellow),
        "blue" | "ansiblue" => Some(Color::AnsiBlue),
        "magenta" | "purple" | "ansimagenta" => Some(Color::AnsiMagenta),
        "cyan" | "ansicyan" => Some(Color::AnsiCyan),
        "white" | "ansiwhite" => Some(Color::AnsiWhite),
        "brightblack" | "blackbright" | "ansiblackbright" => Some(Color::AnsiBlackBright),
        "brightred" | "redbright" | "ansiredbright" => Some(Color::AnsiRedBright),
        "brightgreen" | "greenbright" | "ansigreenbright" => Some(Color::AnsiGreenBright),
        "brightyellow" | "yellowbright" | "ansiyellowbright" => Some(Color::AnsiYellowBright),
        "brightblue" | "bluebright" | "ansibluebright" => Some(Color::AnsiBlueBright),
        "brightmagenta" | "magentabright" | "ansimagentabright" => Some(Color::AnsiMagentaBright),
        "brightcyan" | "cyanbright" | "ansicyanbright" => Some(Color::AnsiCyanBright),
        "brightwhite" | "whitebright" | "ansiwhitebright" => Some(Color::AnsiWhiteBright),
        _ => None,
    }
}

fn normalize_color_name(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{color_to_bg_ansi, color_to_fg_ansi};

    #[test]
    fn theme_json_overrides_semantic_and_ansi_colors() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let _guard = THEME_TEST_LOCK.lock().unwrap();
        let theme = UiColorTheme::from_json(
            r##"{
              "semantic": {"success": "#12ab34"},
              "ansi": {"ansiBlue": "ansiMagenta"},
              "background": {"warning": "ansi256:208"}
            }"##,
        )
        .unwrap();
        set_ui_color_theme(theme);

        assert_eq!(color_to_fg_ansi(Color::Success), "38;2;18;171;52");
        assert_eq!(color_to_fg_ansi(Color::AnsiBlue), "35");
        assert_eq!(color_to_bg_ansi(Color::Warning), "48;5;208");

        clear_ui_color_theme();
    }

    #[test]
    fn missing_theme_file_keeps_default_colors() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let _guard = THEME_TEST_LOCK.lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "missing-poem-ui-colors-{}.json",
            std::process::id()
        ));
        load_ui_color_theme_file(&path).unwrap();

        assert_eq!(color_to_fg_ansi(Color::Suggestion), "36");
    }

    static THEME_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
