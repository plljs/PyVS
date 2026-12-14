//! 国际化管理器。
//!
//! 提供 `I18nManager` 结构体，支持从 TOML 文件加载语言包和带参数的翻译函数。

use crate::{I18nCatalog, Locale};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// 国际化管理器。
///
/// 管理当前语言环境和翻译表。支持从 TOML 文件加载语言包，
/// 由调用方显式传入当前语言。
pub struct I18nManager {
    /// 当前语言标识（如 "zh-CN"、"en-US"）。
    current_locale: String,
    /// 翻译表：locale -> (key -> value)。
    translations: HashMap<String, HashMap<String, String>>,
}

impl I18nManager {
    /// 创建空的管理器。
    pub fn new(locale: impl Into<String>) -> Self {
        let mut manager = Self {
            current_locale: normalize_locale(&locale.into()),
            translations: HashMap::new(),
        };
        manager.load_builtin_catalog();
        manager
    }

    /// 使用默认中文创建管理器。
    ///
    /// 本函数不读取环境变量；迁移规范要求只有配置层读取环境变量。
    /// 需要跟随用户配置时，应由 `poem-config` 解析后调用 `I18nManager::new(locale)`。
    pub fn auto_detect() -> Self {
        Self::new("zh-CN")
    }

    /// 从 TOML 文件加载语言包。
    ///
    /// `path` 是 TOML 文件路径。文件格式为扁平的 `[section]` + `key = "value"`。
    /// 加载后的 key 格式为 `section.key`。
    pub fn load_file(&mut self, path: &Path) -> Result<(), String> {
        let content = fs::read_to_string(path).map_err(|e| {
            self.t_with_args(
                "i18n.manager.readFileFailed",
                &HashMap::from([("e".into(), e.to_string())]),
            )
        })?;
        self.load_toml(&content, None)
    }

    /// 从 TOML 文本加载语言包。
    ///
    /// `source` 是 TOML 文本内容；`locale_override` 可选覆盖语言标识。
    pub fn load_toml(&mut self, source: &str, locale_override: Option<&str>) -> Result<(), String> {
        let table: toml::Table = toml::from_str(source).map_err(|e| {
            self.t_with_args(
                "i18n.manager.parseFailed",
                &HashMap::from([("detail".into(), e.to_string())]),
            )
        })?;

        let locale = locale_override
            .map(normalize_locale)
            .unwrap_or_else(|| self.current_locale.clone());

        let entries = self.translations.entry(locale).or_default();

        for (section, value) in &table {
            match value {
                toml::Value::Table(inner) => {
                    for (key, val) in inner {
                        if let Some(s) = val.as_str() {
                            entries.insert(format!("{}.{}", section, key), s.to_string());
                        }
                    }
                }
                toml::Value::String(s) => {
                    entries.insert(section.clone(), s.clone());
                }
                _ => {}
            }
        }

        Ok(())
    }

    /// 批量加载目录下的语言包文件。
    ///
    /// 扫描 `dir` 下的 `{locale}.toml` 文件并加载。
    pub fn load_dir(&mut self, dir: &Path) -> Result<usize, String> {
        if !dir.exists() {
            return Ok(0);
        }

        let mut count = 0;
        let mut paths = fs::read_dir(dir)
            .map_err(|e| {
                self.t_with_args(
                    "i18n.manager.directoryFailed",
                    &HashMap::from([("detail".into(), e.to_string())]),
                )
            })?
            .map(|entry| {
                entry.map(|item| item.path()).map_err(|e| {
                    self.t_with_args(
                        "i18n.manager.entryFailed",
                        &HashMap::from([("detail".into(), e.to_string())]),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        paths.sort();

        for path in paths {
            if path.extension().and_then(|e| e.to_str()) == Some("toml")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                let content = fs::read_to_string(&path).map_err(|e| {
                    self.t_with_args(
                        "i18n.manager.fileFailed",
                        &HashMap::from([("detail".into(), e.to_string())]),
                    )
                })?;
                self.load_toml(&content, Some(stem))?;
                count += 1;
            }
        }

        Ok(count)
    }

    /// 设置当前语言。
    pub fn set_locale(&mut self, locale: impl Into<String>) {
        self.current_locale = normalize_locale(&locale.into());
    }

    /// 获取当前语言。
    pub fn current_locale(&self) -> &str {
        &self.current_locale
    }

    /// 翻译函数。
    ///
    /// 按当前语言查找 key 对应的翻译文本。如果未找到，返回 key 本身。
    pub fn t(&self, key: &str) -> String {
        self.t_for_locale(&self.current_locale.clone(), key)
    }

    /// 为指定语言翻译。
    pub fn t_for_locale(&self, locale: &str, key: &str) -> String {
        let locale = normalize_locale(locale);
        self.translations
            .get(&locale)
            .and_then(|entries| entries.get(key))
            .or_else(|| {
                if locale == "en-US" {
                    None
                } else {
                    self.translations
                        .get("en-US")
                        .and_then(|entries| entries.get(key))
                }
            })
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }

    /// 带参数的翻译函数。
    ///
    /// 在翻译文本中替换 `{name}` 格式的占位符。
    pub fn t_with_args(&self, key: &str, args: &HashMap<String, String>) -> String {
        let template = self.t(key);
        substitute_args(&template, args)
    }

    /// 获取指定语言的所有 key。
    pub fn keys(&self, locale: &str) -> Vec<&str> {
        let locale = normalize_locale(locale);
        self.translations
            .get(&locale)
            .map(|entries| entries.keys().map(|s| s.as_str()).collect())
            .unwrap_or_default()
    }

    /// 获取已加载的语言列表。
    pub fn locales(&self) -> Vec<&str> {
        self.translations.keys().map(|s| s.as_str()).collect()
    }

    /// 检查指定语言的 key 是否存在。
    pub fn has_key(&self, locale: &str, key: &str) -> bool {
        let locale = normalize_locale(locale);
        self.translations
            .get(&locale)
            .and_then(|entries| entries.get(key))
            .is_some()
    }

    /// 添加单条翻译。
    pub fn add(&mut self, locale: &str, key: impl Into<String>, value: impl Into<String>) {
        self.translations
            .entry(normalize_locale(locale))
            .or_default()
            .insert(key.into(), value.into());
    }

    /// 加载内置旧版完整语言目录。
    fn load_builtin_catalog(&mut self) {
        let catalog = I18nCatalog::builtin();
        for locale in catalog.locales() {
            let Some(entries) = catalog.entries_for_locale(locale) else {
                continue;
            };
            let manager_locale = manager_locale_code(locale);
            let manager_entries = self.translations.entry(manager_locale).or_default();
            for (key, value) in entries {
                manager_entries.insert(key.clone(), value.clone());
            }
        }
    }

    /// 获取指定语言的翻译条目数。
    pub fn len(&self, locale: &str) -> usize {
        let locale = normalize_locale(locale);
        self.translations.get(&locale).map(|e| e.len()).unwrap_or(0)
    }

    /// 是否为空（无任何翻译）。
    pub fn is_empty(&self) -> bool {
        self.translations.values().all(|e| e.is_empty())
    }
}

/// 替换模板中的 `{name}` 占位符。
fn substitute_args(template: &str, args: &HashMap<String, String>) -> String {
    let params = args
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    crate::interpolate_template(template, &params)
}

/// 规范化语言标识。
///
/// 将 `zh_CN.UTF-8` 格式转为 `zh-CN`。
fn normalize_locale(raw: &str) -> String {
    crate::normalize_language_code(raw)
}

fn manager_locale_code(locale: Locale) -> String {
    locale.code().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn manager_creation() {
        let mgr = I18nManager::new("zh-CN");
        assert_eq!(mgr.current_locale(), "zh-CN");
        assert!(!mgr.is_empty());
        assert!(mgr.has_key("zh-CN", "common.error"));
        assert_eq!(mgr.t("common.error"), "错误");
    }

    #[test]
    fn manager_add_and_t() {
        let mut mgr = I18nManager::new("en-US");
        mgr.add("en-US", "greeting", "Hello");
        assert_eq!(mgr.t("greeting"), "Hello");
    }

    #[test]
    fn manager_t_missing_key_returns_key() {
        let mgr = I18nManager::new("en-US");
        assert_eq!(mgr.t("nonexistent"), "nonexistent");
    }

    #[test]
    fn manager_t_with_args() {
        let mut mgr = I18nManager::new("en-US");
        mgr.add("en-US", "tool.running", "Tool {name} is running...");
        let mut args = HashMap::new();
        args.insert("name".to_string(), "grep".to_string());
        assert_eq!(
            mgr.t_with_args("tool.running", &args),
            "Tool grep is running..."
        );
    }

    #[test]
    fn manager_load_toml() {
        let mut mgr = I18nManager::new("zh-CN");
        let toml_content = r#"
[common]
ok = "确定"
cancel = "取消"

[tool]
running = "工具 {name} 执行中..."
"#;
        mgr.load_toml(toml_content, None).unwrap();
        assert_eq!(mgr.t("common.ok"), "确定");
        assert_eq!(mgr.t("common.cancel"), "取消");

        let mut args = HashMap::new();
        args.insert("name".to_string(), "编译".to_string());
        assert_eq!(
            mgr.t_with_args("tool.running", &args),
            "工具 编译 执行中..."
        );
    }

    #[test]
    fn manager_load_toml_with_locale_override() {
        let mut mgr = I18nManager::new("en-US");
        let toml_content = r#"
[common]
hello = "你好"
"#;
        mgr.load_toml(toml_content, Some("zh-CN")).unwrap();
        assert_eq!(mgr.t_for_locale("zh-CN", "common.hello"), "你好");
        assert_eq!(mgr.t_for_locale("en-US", "common.hello"), "common.hello");
    }

    #[test]
    fn manager_load_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("zh-CN.toml");
        fs::write(
            &file_path,
            r#"
[common]
ok = "确定"
"#,
        )
        .unwrap();

        let mut mgr = I18nManager::new("zh-CN");
        mgr.load_file(&file_path).unwrap();
        assert_eq!(mgr.t("common.ok"), "确定");
    }

    #[test]
    fn manager_load_dir() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("en-US.toml"),
            r#"
[common]
ok = "OK"
"#,
        )
        .unwrap();
        fs::write(
            dir.path().join("zh-CN.toml"),
            r#"
[common]
ok = "确定"
"#,
        )
        .unwrap();

        let mut mgr = I18nManager::new("zh-CN");
        let count = mgr.load_dir(dir.path()).unwrap();
        assert_eq!(count, 2);
        assert_eq!(mgr.t_for_locale("en-US", "common.ok"), "OK");
        assert_eq!(mgr.t_for_locale("zh-CN", "common.ok"), "确定");
    }

    #[test]
    fn manager_load_dir_missing() {
        let mut mgr = I18nManager::new("zh-CN");
        let count = mgr.load_dir(Path::new("/nonexistent/path")).unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn manager_keys_and_locales() {
        let mut mgr = I18nManager::new("en");
        mgr.add("en", "a", "A");
        mgr.add("en", "b", "B");
        mgr.add("zh", "a", "甲");

        let en_keys = mgr.keys("en");
        assert!(en_keys.len() > 2);
        assert!(en_keys.contains(&"a"));
        assert!(en_keys.contains(&"b"));

        let locales = mgr.locales();
        assert_eq!(locales.len(), 2);
    }

    #[test]
    fn manager_has_key() {
        let mut mgr = I18nManager::new("en");
        mgr.add("en", "test.key", "value");
        assert!(mgr.has_key("en", "test.key"));
        assert!(!mgr.has_key("en", "missing"));
        assert!(!mgr.has_key("zh", "test.key"));
    }

    #[test]
    fn manager_len() {
        let mut mgr = I18nManager::new("en");
        let initial_len = mgr.len("en");
        assert!(initial_len > 0);
        mgr.add("en", "a", "A");
        mgr.add("en", "b", "B");
        assert_eq!(mgr.len("en"), initial_len + 2);
    }

    #[test]
    fn normalize_locale_removes_encoding() {
        assert_eq!(normalize_locale("zh_CN.UTF-8"), "zh-CN");
        assert_eq!(normalize_locale("en_US"), "en-US");
        assert_eq!(normalize_locale("zh-CN"), "zh-CN");
    }

    #[test]
    fn auto_detect_creates_manager() {
        let mgr = I18nManager::auto_detect();
        // 默认应为 zh-CN（如果环境变量未设置）
        let locale = mgr.current_locale();
        assert!(!locale.is_empty());
    }
}
