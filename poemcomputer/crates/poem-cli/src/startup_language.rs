//! 进程启动时的语言决策：配置优先，其次系统语言，最后中文。
//!
//! `poem_i18n` 按设计不读取环境变量，所以语言必须在入口层解析后注入。这里放在命令行解析之前，
//! 这样 `--help`、参数错误和早期失败也能跟随用户语言，而不是固定显示默认语言。
//! 解析本身是纯函数，便于测试；读取配置文件和环境变量的部分是薄封装。

use poem_i18n::Locale;

/// 从配置值和系统语言变量得到启动语言。
///
/// 优先级：配置里显式写的 `language` > 系统语言（`LC_ALL`、`LC_MESSAGES`、`LANG` 按此顺序，
/// 取第一个非空值） > 中文。配置里写了无法识别的值时视为没配置，继续看系统语言。
/// 系统语言是 `C` / `POSIX` / 无法识别的语种时不当作用户选择，回到中文兜底。
pub fn resolve_startup_language(
    config_language: Option<&str>,
    system_language: Option<&str>,
) -> Locale {
    if let Some(locale) = config_language
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
        .and_then(Locale::from_code)
    {
        return locale;
    }
    if let Some(value) = system_language
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        // 只看语种：en_GB、en_AU 等都归到英文；zh_TW 在当前只有简体资源时同样归到中文。
        let lower = value.to_ascii_lowercase();
        if lower.starts_with("zh") {
            return Locale::Zh;
        }
        if lower.starts_with("en") {
            return Locale::En;
        }
        if lower != "c" && lower != "posix" && !lower.starts_with("c.") {
            // 其它语种（法语、日语等）当前没有资源，用英文比用中文更通用。
            return Locale::En;
        }
    }
    Locale::Zh
}

/// 读取系统语言变量，按 `LC_ALL` > `LC_MESSAGES` > `LANG` 取第一个非空值。
pub fn system_language_from_env() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.trim().is_empty())
}

/// 从用户级设置文件读取 `language`；文件不存在或字段缺失返回 `None`。不会报错，早期启动不能因此失败。
pub fn config_language_from_user_settings() -> Option<String> {
    let raw = std::fs::read_to_string(poem_config::loader::user_settings_file_path()).ok()?;
    let root = poem_config::loader::decode_settings_overlay(&raw).ok()?;
    root.get("language")?.as_str().map(str::to_string)
}

/// 合并后的配置里，是否有某个设置来源**显式写了** `language`。
///
/// 每个设置来源（用户/项目/本地/命令行/托管策略）解析后，没写 `language` 时是空串；
/// 合并结果则会带着内置默认值，所以不能用"合并结果是否等于默认值"来判断——
/// 项目里显式写了和默认值相同的 `zh-CN` 也应该算显式配置。
pub fn language_is_explicit(resolved: &poem_config::ResolvedConfig) -> bool {
    resolved
        .settings_sources
        .iter()
        .any(|source| !source.config.language.trim().is_empty())
}

/// 配置层解析出语言之后调用：只有配置里**显式写了**语言才覆盖启动时已经决定好的语言。
///
/// 没有任何来源写 `language` 时，保留启动时按"配置 > 系统语言 > 中文"决定的语言，
/// 而不是被合并结果里的内置默认值（`zh-CN`）一步覆盖回中文。
/// 另外兜底：用户级设置文件里有 `language`（启动阶段已经读过），也算显式。
pub fn apply_resolved_language(resolved: &poem_config::ResolvedConfig) -> Option<Locale> {
    // 测试进程的语言在启动时固定为英文（见 `test_process_isolation`），且是进程全局状态。
    // 很多测试会构造带 `language` 的配置（有的是 en，有的是 zh）来测配置本身，
    // 如果这里照常设置，先跑的测试就会把全局语言改成别的，后跑的 `contains("英文原文")` 断言随之失败。
    // 需要验证某种语言输出的测试应该用线程局部的 `scoped_language`。
    if cfg!(test) {
        return None;
    }
    let explicit = language_is_explicit(resolved)
        || config_language_from_user_settings().is_some_and(|value| !value.trim().is_empty());
    explicit.then(|| poem_i18n::init_language(&resolved.project.language))
}

/// 在进程最早处调用：决定并设置语言，返回采用的 locale。
pub fn init_startup_language() -> Locale {
    let locale = resolve_startup_language(
        config_language_from_user_settings().as_deref(),
        system_language_from_env().as_deref(),
    );
    poem_i18n::set_language(locale);
    locale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_wins_over_system_language() {
        assert_eq!(
            resolve_startup_language(Some("en-US"), Some("zh_CN.UTF-8")),
            Locale::En
        );
        assert_eq!(
            resolve_startup_language(Some("zh-CN"), Some("en_US.UTF-8")),
            Locale::Zh
        );
        assert_eq!(
            resolve_startup_language(Some("en_US.UTF-8"), None),
            Locale::En
        );
    }

    #[test]
    fn system_language_is_used_when_config_is_missing_or_unusable() {
        for config in [None, Some(""), Some("  "), Some("auto"), Some("klingon")] {
            assert_eq!(
                resolve_startup_language(config, Some("en_US.UTF-8")),
                Locale::En,
                "{config:?}"
            );
            assert_eq!(
                resolve_startup_language(config, Some("zh_CN.UTF-8")),
                Locale::Zh,
                "{config:?}"
            );
        }
        assert_eq!(resolve_startup_language(None, Some("en_GB")), Locale::En);
        assert_eq!(
            resolve_startup_language(None, Some("zh_TW.UTF-8")),
            Locale::Zh
        );
        assert_eq!(resolve_startup_language(None, Some("ZH")), Locale::Zh);
    }

    #[test]
    fn unknown_system_language_prefers_english_and_c_locale_falls_back_to_chinese() {
        assert_eq!(
            resolve_startup_language(None, Some("fr_FR.UTF-8")),
            Locale::En
        );
        assert_eq!(resolve_startup_language(None, Some("ja_JP")), Locale::En);
        assert_eq!(resolve_startup_language(None, Some("C")), Locale::Zh);
        assert_eq!(resolve_startup_language(None, Some("POSIX")), Locale::Zh);
        assert_eq!(resolve_startup_language(None, Some("C.UTF-8")), Locale::Zh);
    }

    #[test]
    fn nothing_configured_falls_back_to_chinese() {
        assert_eq!(resolve_startup_language(None, None), Locale::Zh);
        assert_eq!(resolve_startup_language(None, Some("")), Locale::Zh);
    }

    #[test]
    fn explicit_language_in_any_source_counts_even_when_equal_to_the_default() {
        use poem_config::{
            ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
        };
        let source = |language: &str| {
            let mut config = ProjectConfig::default();
            config.language = language.to_string();
            ResolvedSettingsSource::new(ResolvedSettingSourceKind::ProjectSettings, config, None)
        };
        let resolved = |sources: Vec<ResolvedSettingsSource>| {
            ResolvedConfig::new_with_sources(ProjectConfig::default(), Vec::new(), sources)
        };
        // 项目里显式写了与内置默认值相同的 zh-CN：也算显式。
        assert!(language_is_explicit(&resolved(vec![source("zh-CN")])));
        assert!(language_is_explicit(&resolved(vec![
            source(""),
            source("en-US")
        ])));
        // 所有来源都没写：不算显式（合并结果里的默认值不算数）。
        assert!(!language_is_explicit(&resolved(vec![
            source(""),
            source("  ")
        ])));
        assert!(!language_is_explicit(&resolved(vec![])));
    }
}
