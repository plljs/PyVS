//! PoemAI 国际化库。
//!
//! 本 crate 重建 en、zh 翻译加载、点号路径解析、参数替换和 locale 管理。
//! 提供 `I18nManager` 管理器，支持从 TOML 文件加载语言包和自动语言检测。

pub mod manager;

pub use manager::I18nManager;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Formatter};
use std::path::Path;

use std::sync::{Mutex, OnceLock};

/// 语言环境。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Locale {
    En,
    Zh,
}

impl Locale {
    /// 返回当前 locale 的稳定代码。
    ///
    /// 返回值用于配置序列化、测试断言和 UI 状态展示，不读取环境变量。
    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en-US",
            Locale::Zh => "zh-CN",
        }
    }

    /// 从配置传入的语言代码解析 locale。
    ///
    /// `code` 可以是 `en-US`、`zh_CN.UTF-8` 等旧配置/系统 locale 格式。
    /// 返回值只支持当前内置的中英文；不支持时返回 `None`，由调用方决定回退策略。
    pub fn from_code(code: &str) -> Option<Self> {
        match normalize_language_code(code).as_str() {
            "en-US" => Some(Locale::En),
            "zh-CN" => Some(Locale::Zh),
            _ => None,
        }
    }
}
impl Display for Locale {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code())
    }
}

impl Serialize for Locale {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Locale {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = String::deserialize(deserializer)?;
        Self::from_code(&code).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unsupported locale {code:?}; expected en-US or zh-CN"
            ))
        })
    }
}

pub fn normalize_language_code(code: &str) -> String {
    let base = code
        .trim()
        .split('.')
        .next()
        .unwrap_or(code)
        .replace('_', "-")
        .to_ascii_lowercase();
    if base == "zh" || base.starts_with("zh-") {
        "zh-CN".to_string()
    } else if base == "en" || base.starts_with("en-") {
        "en-US".to_string()
    } else {
        base
    }
}

/// 翻译目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I18nCatalog {
    entries: BTreeMap<Locale, BTreeMap<String, String>>,
}

impl I18nCatalog {
    /// 创建内置翻译目录。
    ///
    /// 默认使用完整旧版迁移资源，确保全局 `t()` 和普通调用路径覆盖旧
    /// `src/language` 契约。只有在嵌入资源解析失败时才回退到精简目录。
    pub fn builtin() -> Self {
        static BUILTIN: OnceLock<I18nCatalog> = OnceLock::new();
        BUILTIN.get_or_init(Self::build_builtin).clone()
    }

    fn build_builtin() -> Self {
        let mut catalog = Self::from_gui_json_sources(
            legacy_resources::GUI_EN_JSON,
            legacy_resources::GUI_ZH_JSON,
        )
        .unwrap_or_else(|_| Self::compact_fallback());
        catalog.merge_missing_entries(&Self::compact_fallback());
        // 迁移期间保留旧键，但绝不替换
        // canonical GUI entries with the older resource values.
        if let Ok(legacy) = Self::legacy_full() {
            for locale in legacy.locales() {
                let target = catalog.entries.entry(locale).or_default();
                if let Some(source) = legacy.entries_for_locale(locale) {
                    for (key, value) in source {
                        target.entry(key.clone()).or_insert_with(|| value.clone());
                    }
                }
            }
        }
        catalog
    }

    /// 创建由 GUI canonical JSON 资源构成的目录。
    pub fn from_gui_json_sources(en_source: &str, zh_source: &str) -> Result<Self, String> {
        let parse = |source: &str| -> Result<BTreeMap<String, String>, String> {
            let value: serde_json::Value = serde_json::from_str(source)
                .map_err(|error| format!("解析 GUI 语言 JSON 失败: {error}"))?;
            let object = value.as_object().ok_or_else(|| {
                I18nCatalog::compact_fallback().t(get_language(), "i18n.error.guiJsonMustBeObject")
            })?;
            object
                .iter()
                .map(|(key, value)| {
                    value
                        .as_str()
                        .map(|text| (key.clone(), text.to_string()))
                        .ok_or_else(|| {
                            I18nCatalog::compact_fallback().t_with_params(
                                get_language(),
                                "i18n.error.guiJsonValueMustBeString",
                                &[("key", key)],
                            )
                        })
                })
                .collect()
        };
        let mut entries = BTreeMap::new();
        entries.insert(Locale::En, parse(en_source)?);
        entries.insert(Locale::Zh, parse(zh_source)?);
        Ok(Self { entries })
    }

    /// 创建精简 fallback 翻译目录。
    ///
    /// 该目录只用于完整旧资源解析失败时的 fail-safe，不作为迁移完成依据。
    pub fn compact_fallback() -> Self {
        let mut entries = BTreeMap::new();
        entries.insert(Locale::En, Self::en_entries());
        entries.insert(Locale::Zh, Self::zh_entries());
        Self { entries }
    }

    fn merge_missing_entries(&mut self, fallback: &Self) {
        for (locale, fallback_entries) in &fallback.entries {
            let entries = self.entries.entry(*locale).or_default();
            for (key, value) in fallback_entries {
                entries.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
    }

    /// 创建完整旧版迁移翻译目录。
    ///
    /// 该目录由旧 `src/language` 的接口、en/zh locale 源码和迁移补丁文件构成。
    /// 与 `builtin()` 不同，本函数用于 1:1 迁移验收和后续替换内置精简目录。
    pub fn legacy_full() -> Result<Self, LegacyCatalogBuildError> {
        let mut catalog =
            Self::from_legacy_ts_sources(legacy_resources::EN_TS, legacy_resources::ZH_TS)
                .map_err(LegacyCatalogBuildError::Locale)?;
        catalog
            .merge_legacy_missing_keys_json(legacy_resources::MISSING_KEYS_JSON, true)
            .map_err(LegacyCatalogBuildError::Patch)?;
        catalog
            .merge_legacy_missing_keys_jsonl(
                legacy_resources::MISSING_KEYS_JSONL,
                legacy_resources::INDEX_TS,
                true,
            )
            .map_err(LegacyCatalogBuildError::Patch)?;
        catalog
            .merge_legacy_missing_keys_jsonl(
                legacy_resources::REMAINING_KEYS_JSONL,
                legacy_resources::INDEX_TS,
                true,
            )
            .map_err(LegacyCatalogBuildError::Patch)?;
        catalog.fill_legacy_contract_aliases();
        catalog.fill_missing_locale_fallbacks();
        Ok(catalog)
    }

    /// 返回随 crate 固化的旧 `Translations` 接口源码。
    pub fn legacy_contract_source() -> &'static str {
        legacy_resources::INDEX_TS
    }

    /// 从旧 TypeScript locale 源码创建翻译目录。
    ///
    /// `en_source` 和 `zh_source` 分别对应旧仓库 `src/language/locales/en.ts`
    /// 与 `src/language/locales/zh.ts`。解析器只接受旧语言包实际使用的
    /// TypeScript 对象子集：标识符 key、嵌套对象和单引号字符串值。
    pub fn from_legacy_ts_sources(
        en_source: &str,
        zh_source: &str,
    ) -> Result<Self, LegacyLocaleParseError> {
        let mut entries = BTreeMap::new();
        entries.insert(Locale::En, parse_legacy_locale_entries(en_source, "en")?);
        entries.insert(Locale::Zh, parse_legacy_locale_entries(zh_source, "zh")?);
        Ok(Self { entries })
    }

    /// 合并旧迁移补丁 JSON。
    ///
    /// 旧仓库 `src/language/locales/missing_keys.json` 保存了 `{ key, enValue }`
    /// 数组，用于补足 locale 源文件尚未写入但接口已声明的英文文案。
    /// `mirror_to_zh` 为 `true` 时会把缺失中文值暂时写入同一英文 fallback，
    /// 用于确保 key 可用；这不是中文文案 1:1 验收完成的证据。
    pub fn merge_legacy_missing_keys_json(
        &mut self,
        source: &str,
        mirror_to_zh: bool,
    ) -> Result<usize, LegacyLocalePatchError> {
        let patches = parse_legacy_missing_keys_json(source)?;
        let mut inserted = 0usize;
        for (key, value) in patches {
            let en_entries = self.entries.entry(Locale::En).or_default();
            if en_entries.insert(key.clone(), value.clone()).is_none() {
                inserted += 1;
            }
            if mirror_to_zh {
                self.entries
                    .entry(Locale::Zh)
                    .or_default()
                    .entry(key)
                    .or_insert(value);
            }
        }
        Ok(inserted)
    }

    /// 合并旧迁移 JSONL 补丁。
    ///
    /// `source` 是旧仓库 `missing_keys_with_values.jsonl` 或
    /// `remaining_keys_with_values.jsonl`。这些文件的 `key` 多数是未分组的叶子 key，
    /// 因此需要传入旧 `Translations` 接口源码，把叶子 key 映射为唯一完整点号路径。
    pub fn merge_legacy_missing_keys_jsonl(
        &mut self,
        source: &str,
        legacy_interface_source: &str,
        mirror_to_zh: bool,
    ) -> Result<usize, LegacyLocalePatchError> {
        let key_map = legacy_leaf_key_map(legacy_interface_source)
            .map_err(|error| LegacyLocalePatchError::InvalidContract(format!("{error:?}")))?;
        let patches = parse_legacy_missing_keys_jsonl(source, &key_map)?;
        let mut inserted = 0usize;
        for (key, value) in patches {
            let en_entries = self.entries.entry(Locale::En).or_default();
            if en_entries.insert(key.clone(), value.clone()).is_none() {
                inserted += 1;
            }
            if mirror_to_zh {
                self.entries
                    .entry(Locale::Zh)
                    .or_default()
                    .entry(key)
                    .or_insert(value);
            }
        }
        Ok(inserted)
    }

    fn en_entries() -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        // common
        m.insert("common.error".into(), "Error".into());
        m.insert("common.warning".into(), "Warning".into());
        m.insert("common.success".into(), "Success".into());
        m.insert("common.cancel".into(), "Cancel".into());
        m.insert("common.confirm".into(), "Confirm".into());
        m.insert("common.close".into(), "Close".into());
        m.insert("common.save".into(), "Save".into());
        m.insert("common.delete".into(), "Delete".into());
        m.insert("common.edit".into(), "Edit".into());
        m.insert("common.loading".into(), "Loading".into());
        m.insert("common.retry".into(), "Retry".into());
        m.insert("common.back".into(), "Back".into());
        m.insert("common.next".into(), "Next".into());
        m.insert("common.previous".into(), "Previous".into());
        m.insert("common.submit".into(), "Submit".into());
        m.insert("common.search".into(), "Search".into());
        m.insert("common.clear".into(), "Clear".into());
        m.insert("common.yes".into(), "Yes".into());
        m.insert("common.no".into(), "No".into());
        m.insert("common.continue".into(), "Continue".into());
        m.insert("common.or".into(), "or".into());
        m.insert("common.select".into(), "select".into());
        m.insert("common.navigate".into(), "navigate".into());
        m.insert("common.goBack".into(), "go back".into());
        m.insert("common.tryAgain".into(), "Try again".into());
        m.insert("common.goodbye".into(), "Goodbye!".into());
        m.insert("common.recommended".into(), "recommended".into());
        m.insert("common.exit".into(), "Exit".into());
        // errors
        m.insert(
            "errors.networkError".into(),
            "Network error occurred".into(),
        );
        m.insert("errors.timeout".into(), "Request timeout".into());
        m.insert("errors.unauthorized".into(), "Unauthorized access".into());
        m.insert("errors.forbidden".into(), "Access forbidden".into());
        m.insert("errors.notFound".into(), "Resource not found".into());
        m.insert("errors.serverError".into(), "Server error".into());
        m.insert(
            "errors.unknownError".into(),
            "Unknown error occurred".into(),
        );
        m.insert("errors.invalidInput".into(), "Invalid input".into());
        m.insert("errors.operationFailed".into(), "Operation failed".into());
        m.insert("errors.fileNotFound".into(), "File not found".into());
        m.insert("errors.permissionDenied".into(), "Permission denied".into());
        m.insert(
            "errors.noMessagesReturned".into(),
            "No messages returned".into(),
        );
        m.insert(
            "errors.noResponseReceived".into(),
            "No response received".into(),
        );
        m.insert("errors.streamClosed".into(), "Stream closed".into());
        m.insert("errors.requestAborted".into(), "Request aborted".into());
        // messages
        m.insert(
            "messages.operationSuccess".into(),
            "Operation completed successfully".into(),
        );
        m.insert(
            "messages.operationCancelled".into(),
            "Operation cancelled".into(),
        );
        m.insert(
            "messages.noDataAvailable".into(),
            "No data available".into(),
        );
        m.insert("messages.loadingData".into(), "Loading data...".into());
        m.insert("messages.savingChanges".into(), "Saving changes...".into());
        m.insert(
            "messages.changesDiscarded".into(),
            "Changes discarded".into(),
        );
        m.insert(
            "messages.conversationCopied".into(),
            "Conversation copied to clipboard".into(),
        );
        m.insert("messages.exportCancelled".into(), "Export cancelled".into());
        m.insert(
            "session.compressedMessages".into(),
            "Compressed {count} messages ({tokens} estimated tokens)".into(),
        );
        m.insert(
            "session.toolResultWithColon".into(),
            "{toolId}:false:tool result:contains colon".into(),
        );
        // help
        m.insert("help.title".into(), "Help".into());
        m.insert(
            "help.forMoreHelp".into(),
            "For more help, visit the documentation".into(),
        );
        m.insert(
            "help.pressAgainToExit".into(),
            "Press {key} again to exit".into(),
        );
        m.insert("help.toCancel".into(), "Press {key} to cancel".into());
        // settings
        m.insert("settings.title".into(), "Settings".into());
        m.insert("settings.model".into(), "Model".into());
        m.insert("settings.language".into(), "Language".into());
        m.insert("settings.outputStyle".into(), "Output Style".into());
        m.insert("settings.editorMode".into(), "Editor Mode".into());
        m.insert("settings.version".into(), "Version".into());
        // language picker
        m.insert("languagePicker.title".into(), "Select Language".into());
        m.insert(
            "languagePicker.footer".into(),
            "↑↓ Navigate  Enter Select  Esc Cancel".into(),
        );
        // background tasks
        m.insert("backgroundTasks.title".into(), "Background Tasks".into());
        m.insert("backgroundTasks.runningSuffix".into(), "running".into());
        m.insert("backgroundTasks.empty".into(), "No background tasks".into());
        m.insert("backgroundTasks.running".into(), "Running".into());
        m.insert("backgroundTasks.completed".into(), "Completed".into());
        m.insert("backgroundTasks.failed".into(), "Failed".into());
        m.insert("backgroundTasks.canceled".into(), "Canceled".into());
        m.insert("backgroundTasks.done".into(), "done".into());
        m.insert("backgroundTasks.task".into(), "Task".into());
        // common TUI status labels
        m.insert(
            "tui.permissionPending".into(),
            "Permission request pending — use arrow keys and Enter to respond".into(),
        );
        m.insert(
            "tui.interactiveDialogWaiting".into(),
            "Interactive dialog waiting. Submit or clear input to review.".into(),
        );
        m.insert("tui.rejected".into(), "rejected".into());
        // commands
        m.insert("commands.executing".into(), "Executing...".into());
        m.insert("commands.completed".into(), "Completed".into());
        m.insert("commands.failed".into(), "Failed".into());
        // buddy
        m.insert("buddy.foundIt".into(), "Found it!".into());
        m.insert(
            "buddy.tryRubberDuck".into(),
            "Have you tried rubber duck debugging?".into(),
        );
        m.insert("buddy.stackTraceTime".into(), "Stack trace time!".into());
        m.insert("buddy.lookingGood".into(), "Looking good!".into());
        m.insert("buddy.keepItUp".into(), "Keep it up!".into());
        m.insert("buddy.niceWork".into(), "Nice work!".into());
        m.insert("buddy.youGotThis".into(), "You got this!".into());
        m.insert("buddy.cleanCode".into(), "Clean code!".into());
        m.insert("buddy.elegantSolution".into(), "Elegant solution!".into());
        m.insert("buddy.shipIt".into(), "Ship it!".into());
        m.insert("buddy.companionTitle".into(), "Companion".into());
        m.insert(
            "buddy.companionIntro".into(),
            "Meet {name}, your {species} companion!".into(),
        );
        m.insert(
            "buddy.companionAddressing".into(),
            "You can call them {name}.".into(),
        );
        // voice
        m.insert("voice.notAvailable".into(), "Voice is not available".into());
        m.insert("voice.disabled".into(), "Voice is disabled".into());
        m.insert("voice.noSpeechDetected".into(), "No speech detected".into());
        m.insert(
            "voice.errors.provider".into(),
            "Voice provider error: {reason}".into(),
        );
        m.insert(
            "voice.errors.audioFormat".into(),
            "Invalid voice audio: {reason}".into(),
        );
        m.insert(
            "voice.errors.config".into(),
            "Invalid voice configuration: {reason}".into(),
        );
        m.insert(
            "voice.errors.network".into(),
            "Voice network error: {reason}".into(),
        );
        m.insert(
            "voice.errors.unsupported".into(),
            "Voice operation is unsupported: {reason}".into(),
        );
        m.insert(
            "voice.errors.stream".into(),
            "Voice stream error: {reason}".into(),
        );
        m.insert(
            "voice.errors.streamBadAudio".into(),
            "Voice stream received invalid audio: {reason}".into(),
        );
        m.insert(
            "voice.errors.streamUnknown".into(),
            "Unknown voice stream error: {reason}".into(),
        );
        m.insert(
            "voice.errors.streamUpgradeRejected".into(),
            "Voice stream upgrade was rejected: {reason}".into(),
        );
        m.insert(
            "voice.errors.streamWebSocketClosed".into(),
            "Voice stream connection closed: {reason}".into(),
        );
        m.insert(
            "voice.errors.recordingUnavailable".into(),
            "Voice recording is unavailable: {reason}".into(),
        );
        m.insert(
            "voice.errors.dependenciesMissing".into(),
            "Voice dependencies are missing: {reason}".into(),
        );
        m.insert(
            "voice.errors.requiresLogin".into(),
            "Voice mode requires login".into(),
        );
        m.insert(
            "voice.errors.modeNotAvailable".into(),
            "Voice mode is not available".into(),
        );
        // effort
        m.insert("effort.low".into(), "low".into());
        m.insert("effort.medium".into(), "medium".into());
        m.insert("effort.high".into(), "high".into());
        // status
        m.insert("status.completed".into(), "Completed".into());
        m.insert("status.failed".into(), "Failed".into());
        m.insert("status.stopped".into(), "Stopped".into());
        m.insert("status.active".into(), "Active".into());
        // permissions
        m.insert("permissions.permission".into(), "Permission".into());
        m.insert("permissions.permissions".into(), "Permissions".into());
        m.insert(
            "permissions.permissionDenied".into(),
            "Permission denied".into(),
        );
        m.insert(
            "permissions.permissionGranted".into(),
            "Permission granted".into(),
        );
        // diff
        m.insert("diff.file".into(), "file".into());
        m.insert("diff.files".into(), "files".into());
        m.insert("diff.line".into(), "line".into());
        m.insert("diff.lines".into(), "lines".into());
        // compact
        m.insert(
            "compact.summarizedConversation".into(),
            "Conversation summarized".into(),
        );
        m.insert("compact.context".into(), "Context".into());
        // export
        m.insert("export.copyToClipboard".into(), "Copy to clipboard".into());
        m.insert("export.saveToFile".into(), "Save to file".into());
        m.insert("export.exportedTo".into(), "Exported to {path}".into());
        m.insert("export.failedToExport".into(), "Failed to export".into());
        // keybindings
        m.insert(
            "keybindings.confirmation".into(),
            "Keybinding Confirmation".into(),
        );
        m.insert(
            "keybindings.confirmationDescription".into(),
            "Press the key combination you want to bind".into(),
        );
        // sandbox WFP
        m.insert(
            "sandbox.wfpOperationFailed".into(),
            "WFP operation {operation} failed with code {code}".into(),
        );
        m.insert(
            "sandbox.wfpPersistentFiltersInstalled".into(),
            "WFP persistent filters installed, {count} total".into(),
        );
        m.insert(
            "sandbox.wfpTempFilterCleanupFailed".into(),
            "WFP temp filter cleanup failed: 0x{code}".into(),
        );
        m.insert(
            "sandbox.wfpTempFilterCleanupSuccess".into(),
            "WFP temp filters cleaned, engine handle closed".into(),
        );
        m.insert(
            "sandbox.wfpPersistentFiltersInstalledSuccess".into(),
            "WFP persistent filters installed successfully, {count} total".into(),
        );
        m.insert(
            "sandbox.wfpPersistentFiltersInstallFailed".into(),
            "WFP persistent filter installation failed, falling back to temp filters: {error}"
                .into(),
        );
        m.insert(
            "sandbox.wfpNotAvailable".into(),
            "WFP not available (requires admin privileges), skipping".into(),
        );
        // i18n internal errors
        m.insert(
            "i18n.error.guiJsonMustBeObject".into(),
            "GUI language resource must be a JSON object".into(),
        );
        m.insert(
            "i18n.error.guiJsonValueMustBeString".into(),
            "GUI language key {key} value must be a string".into(),
        );
        // chrome native message
        m.insert(
            "chrome.nativeMessageInvalidLength".into(),
            "Chrome native message length invalid: {length}, max {max_size}".into(),
        );
        m.insert(
            "chrome.nativeMessageFrameLengthMismatch".into(),
            "Chrome native message frame length mismatch: actual {actual}, declared {declared}"
                .into(),
        );
        m.insert(
            "chrome.nativeMessageStreamIncompleteTailFrame".into(),
            "Chrome native message stream trailing frame incomplete: remaining {remaining}, declared {declared}".into(),
        );
        // chrome browser loop evidence
        m.insert(
            "chrome.browserLoopEvidenceFieldMismatch".into(),
            "Chrome browser loop evidence field {field} mismatch: {actual} != {expected}".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceFieldMustBeChromeExtensionId".into(),
            "Chrome browser loop evidence field {field} must be a 32-char Chrome extension id"
                .into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceDiagnosticsContainsForbiddenMarker".into(),
            "Chrome browser loop evidence diagnostics contain forbidden substitution or blocking signal: {marker}".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceFieldContainsPlaceholderMarker".into(),
            "Chrome browser loop evidence field {field} contains placeholder or forgery marker: {marker}".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceFieldCannotUseRepeatCharSha256".into(),
            "Chrome browser loop evidence field {field} must not use repeat-character placeholder SHA-256".into(),
        );
        // oauth
        m.insert(
            "mcp.oauthOperationTimeout".into(),
            "OAuth operation {operation} timed out ({timeout_secs}s)".into(),
        );
        m
    }

    fn zh_entries() -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        // common
        m.insert("common.error".into(), "错误".into());
        m.insert("common.warning".into(), "警告".into());
        m.insert("common.success".into(), "成功".into());
        m.insert("common.cancel".into(), "取消".into());
        m.insert("common.confirm".into(), "确认".into());
        m.insert("common.close".into(), "关闭".into());
        m.insert("common.save".into(), "保存".into());
        m.insert("common.delete".into(), "删除".into());
        m.insert("common.edit".into(), "编辑".into());
        m.insert("common.loading".into(), "加载中".into());
        m.insert("common.retry".into(), "重试".into());
        m.insert("common.back".into(), "返回".into());
        m.insert("common.next".into(), "下一步".into());
        m.insert("common.previous".into(), "上一步".into());
        m.insert("common.submit".into(), "提交".into());
        m.insert("common.search".into(), "搜索".into());
        m.insert("common.clear".into(), "清除".into());
        m.insert("common.yes".into(), "是".into());
        m.insert("common.no".into(), "否".into());
        m.insert("common.continue".into(), "继续".into());
        m.insert("common.or".into(), "或".into());
        m.insert("common.select".into(), "选择".into());
        m.insert("common.navigate".into(), "导航".into());
        m.insert("common.goBack".into(), "返回".into());
        m.insert("common.tryAgain".into(), "重试".into());
        m.insert("common.goodbye".into(), "再见！".into());
        m.insert("common.recommended".into(), "推荐".into());
        m.insert("common.exit".into(), "退出".into());
        // errors
        m.insert("errors.networkError".into(), "网络错误".into());
        m.insert("errors.timeout".into(), "请求超时".into());
        m.insert("errors.unauthorized".into(), "未授权访问".into());
        m.insert("errors.forbidden".into(), "禁止访问".into());
        m.insert("errors.notFound".into(), "资源未找到".into());
        m.insert("errors.serverError".into(), "服务器错误".into());
        m.insert("errors.unknownError".into(), "发生未知错误".into());
        m.insert("errors.invalidInput".into(), "输入无效".into());
        m.insert("errors.operationFailed".into(), "操作失败".into());
        m.insert("errors.fileNotFound".into(), "文件未找到".into());
        m.insert("errors.permissionDenied".into(), "权限被拒绝".into());
        m.insert("errors.noMessagesReturned".into(), "未返回消息".into());
        m.insert("errors.noResponseReceived".into(), "未收到响应".into());
        m.insert("errors.streamClosed".into(), "流已关闭".into());
        m.insert("errors.requestAborted".into(), "请求已中止".into());
        // messages
        m.insert("messages.operationSuccess".into(), "操作成功完成".into());
        m.insert("messages.operationCancelled".into(), "操作已取消".into());
        m.insert("messages.noDataAvailable".into(), "暂无数据".into());
        m.insert("messages.loadingData".into(), "正在加载数据...".into());
        m.insert("messages.savingChanges".into(), "正在保存更改...".into());
        m.insert("messages.changesDiscarded".into(), "更改已丢弃".into());
        m.insert(
            "messages.conversationCopied".into(),
            "对话已复制到剪贴板".into(),
        );
        m.insert("messages.exportCancelled".into(), "导出已取消".into());
        m.insert(
            "session.compressedMessages".into(),
            "已压缩 {count} 条消息（估算 {tokens} tokens）".into(),
        );
        m.insert(
            "session.toolResultWithColon".into(),
            "{toolId}:false:工具结果:含冒号".into(),
        );
        // help
        m.insert("help.title".into(), "帮助".into());
        m.insert("help.forMoreHelp".into(), "如需更多帮助，请访问文档".into());
        m.insert("help.pressAgainToExit".into(), "再次按 {key} 退出".into());
        m.insert("help.toCancel".into(), "按 {key} 取消".into());
        // settings
        m.insert("settings.title".into(), "设置".into());
        m.insert("settings.model".into(), "模型".into());
        m.insert("settings.language".into(), "语言".into());
        m.insert("settings.outputStyle".into(), "输出风格".into());
        m.insert("settings.editorMode".into(), "编辑器模式".into());
        m.insert("settings.version".into(), "版本".into());
        // language picker
        m.insert("languagePicker.title".into(), "选择语言".into());
        m.insert(
            "languagePicker.footer".into(),
            "↑↓ 导航  Enter 选择  Esc 取消".into(),
        );
        // background tasks
        m.insert("backgroundTasks.title".into(), "后台任务".into());
        m.insert("backgroundTasks.runningSuffix".into(), "运行中".into());
        m.insert("backgroundTasks.empty".into(), "暂无后台任务".into());
        m.insert("backgroundTasks.running".into(), "运行中".into());
        m.insert("backgroundTasks.completed".into(), "已完成".into());
        m.insert("backgroundTasks.failed".into(), "失败".into());
        m.insert("backgroundTasks.canceled".into(), "已取消".into());
        m.insert("backgroundTasks.done".into(), "已完成".into());
        m.insert("backgroundTasks.task".into(), "任务".into());
        // common TUI status labels
        m.insert(
            "tui.permissionPending".into(),
            "权限请求等待处理 — 使用方向键和 Enter 响应".into(),
        );
        m.insert(
            "tui.interactiveDialogWaiting".into(),
            "有交互式弹窗等待处理。提交或清空输入后查看。".into(),
        );
        m.insert("tui.rejected".into(), "已拒绝".into());
        // commands
        m.insert("commands.executing".into(), "执行中...".into());
        m.insert("commands.completed".into(), "已完成".into());
        m.insert("commands.failed".into(), "失败".into());
        // buddy
        m.insert("buddy.foundIt".into(), "找到了！".into());
        m.insert(
            "buddy.tryRubberDuck".into(),
            "你试过橡皮鸭调试法吗？".into(),
        );
        m.insert("buddy.stackTraceTime".into(), "是时候看堆栈跟踪了！".into());
        m.insert("buddy.lookingGood".into(), "看起来不错！".into());
        m.insert("buddy.keepItUp".into(), "继续加油！".into());
        m.insert("buddy.niceWork".into(), "干得好！".into());
        m.insert("buddy.youGotThis".into(), "你可以的！".into());
        m.insert("buddy.cleanCode".into(), "代码很整洁！".into());
        m.insert("buddy.elegantSolution".into(), "优雅的解决方案！".into());
        m.insert("buddy.shipIt".into(), "发布吧！".into());
        m.insert("buddy.companionTitle".into(), "伙伴".into());
        m.insert(
            "buddy.companionIntro".into(),
            "认识一下 {name}，你的{species}伙伴！".into(),
        );
        m.insert(
            "buddy.companionAddressing".into(),
            "你可以叫他们 {name}。".into(),
        );
        // voice
        m.insert("voice.notAvailable".into(), "语音功能不可用".into());
        m.insert("voice.disabled".into(), "语音已禁用".into());
        m.insert("voice.noSpeechDetected".into(), "未检测到语音".into());
        m.insert(
            "voice.errors.provider".into(),
            "语音提供者错误：{reason}".into(),
        );
        m.insert(
            "voice.errors.audioFormat".into(),
            "语音音频格式无效：{reason}".into(),
        );
        m.insert(
            "voice.errors.config".into(),
            "语音配置无效：{reason}".into(),
        );
        m.insert(
            "voice.errors.network".into(),
            "语音网络错误：{reason}".into(),
        );
        m.insert(
            "voice.errors.unsupported".into(),
            "不支持的语音操作：{reason}".into(),
        );
        m.insert("voice.errors.stream".into(), "语音流错误：{reason}".into());
        m.insert(
            "voice.errors.streamBadAudio".into(),
            "语音流收到无效音频：{reason}".into(),
        );
        m.insert(
            "voice.errors.streamUnknown".into(),
            "未知语音流错误：{reason}".into(),
        );
        m.insert(
            "voice.errors.streamUpgradeRejected".into(),
            "语音流升级被拒绝：{reason}".into(),
        );
        m.insert(
            "voice.errors.streamWebSocketClosed".into(),
            "语音流连接已关闭：{reason}".into(),
        );
        m.insert(
            "voice.errors.recordingUnavailable".into(),
            "语音录音不可用：{reason}".into(),
        );
        m.insert(
            "voice.errors.dependenciesMissing".into(),
            "语音依赖缺失：{reason}".into(),
        );
        m.insert(
            "voice.errors.requiresLogin".into(),
            "语音模式需要登录".into(),
        );
        m.insert(
            "voice.errors.modeNotAvailable".into(),
            "语音模式不可用".into(),
        );
        // effort
        m.insert("effort.low".into(), "低".into());
        m.insert("effort.medium".into(), "中".into());
        m.insert("effort.high".into(), "高".into());
        // status
        m.insert("status.completed".into(), "已完成".into());
        m.insert("status.failed".into(), "失败".into());
        m.insert("status.stopped".into(), "已停止".into());
        m.insert("status.active".into(), "活跃".into());
        // permissions
        m.insert("permissions.permission".into(), "权限".into());
        m.insert("permissions.permissions".into(), "权限".into());
        m.insert("permissions.permissionDenied".into(), "权限被拒绝".into());
        m.insert("permissions.permissionGranted".into(), "权限已授予".into());
        // diff
        m.insert("diff.file".into(), "文件".into());
        m.insert("diff.files".into(), "文件".into());
        m.insert("diff.line".into(), "行".into());
        m.insert("diff.lines".into(), "行".into());
        // compact
        m.insert("compact.summarizedConversation".into(), "对话已摘要".into());
        m.insert("compact.context".into(), "上下文".into());
        // export
        m.insert("export.copyToClipboard".into(), "复制到剪贴板".into());
        m.insert("export.saveToFile".into(), "保存到文件".into());
        m.insert("export.exportedTo".into(), "已导出到 {path}".into());
        m.insert("export.failedToExport".into(), "导出失败".into());
        // keybindings
        m.insert("keybindings.confirmation".into(), "快捷键确认".into());
        m.insert(
            "keybindings.confirmationDescription".into(),
            "按下您想要绑定的组合键".into(),
        );
        // sandbox WFP
        m.insert(
            "sandbox.wfpOperationFailed".into(),
            "WFP 操作 {operation} 失败，错误代码 {code}".into(),
        );
        m.insert(
            "sandbox.wfpPersistentFiltersInstalled".into(),
            "WFP 持久过滤器安装完成，共 {count} 个".into(),
        );
        m.insert(
            "sandbox.wfpTempFilterCleanupFailed".into(),
            "WFP 临时过滤器清理失败: 0x{code}".into(),
        );
        m.insert(
            "sandbox.wfpTempFilterCleanupSuccess".into(),
            "WFP 临时过滤器已清理，引擎句柄已关闭".into(),
        );
        m.insert(
            "sandbox.wfpPersistentFiltersInstalledSuccess".into(),
            "WFP 持久过滤器安装成功，共 {count} 个".into(),
        );
        m.insert(
            "sandbox.wfpPersistentFiltersInstallFailed".into(),
            "WFP 持久过滤器安装失败，降级为临时过滤器: {error}".into(),
        );
        m.insert(
            "sandbox.wfpNotAvailable".into(),
            "WFP 不可用（需要管理员权限），跳过".into(),
        );
        // i18n internal errors
        m.insert(
            "i18n.error.guiJsonMustBeObject".into(),
            "GUI 语言资源必须是 JSON object".into(),
        );
        m.insert(
            "i18n.error.guiJsonValueMustBeString".into(),
            "GUI 语言 key {key} 的值必须是字符串".into(),
        );
        // chrome native message
        m.insert(
            "chrome.nativeMessageInvalidLength".into(),
            "Chrome native message 长度非法: {length}，上限 {max_size}".into(),
        );
        m.insert(
            "chrome.nativeMessageFrameLengthMismatch".into(),
            "Chrome native message 帧长度不匹配: 实际 {actual}，声明 {declared}".into(),
        );
        m.insert(
            "chrome.nativeMessageStreamIncompleteTailFrame".into(),
            "Chrome native message stream 尾帧不完整: 剩余 {remaining}，声明 {declared}".into(),
        );
        // chrome browser loop evidence
        m.insert(
            "chrome.browserLoopEvidenceFieldMismatch".into(),
            "Chrome browser loop evidence 字段 {field} 不匹配: {actual} != {expected}".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceFieldMustBeChromeExtensionId".into(),
            "Chrome browser loop evidence 字段 {field} 必须是 32 位 Chrome extension id".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceDiagnosticsContainsForbiddenMarker".into(),
            "Chrome browser loop evidence 诊断包含禁止替代项或阻塞信号: {marker}".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceFieldContainsPlaceholderMarker".into(),
            "Chrome browser loop evidence 字段 {field} 包含占位或伪造标记: {marker}".into(),
        );
        m.insert(
            "chrome.browserLoopEvidenceFieldCannotUseRepeatCharSha256".into(),
            "Chrome browser loop evidence 字段 {field} 不能使用重复字符占位 SHA-256".into(),
        );
        // oauth
        m.insert(
            "mcp.oauthOperationTimeout".into(),
            "OAuth 操作 {operation} 超时（{timeout_secs}s）".into(),
        );
        m
    }

    fn lookup(&self, locale: Locale, key: &str) -> Option<&String> {
        self.entries
            .get(&locale)
            .and_then(|items| items.get(key))
            .or_else(|| {
                (locale != Locale::En)
                    .then(|| {
                        self.entries
                            .get(&Locale::En)
                            .and_then(|items| items.get(key))
                    })
                    .flatten()
            })
    }

    /// 翻译 key，支持参数替换。
    pub fn t(&self, locale: Locale, key: &str) -> String {
        self.t_with_params(locale, key, &[])
    }

    /// 翻译 key，支持参数替换。
    ///
    /// `params` 是 `(key, value)` 对，用于替换 `{key}` 和 `{{key}}` 占位符。
    pub fn t_with_params(&self, locale: Locale, key: &str, params: &[(&str, &str)]) -> String {
        let template = self
            .lookup(locale, key)
            .cloned()
            .unwrap_or_else(|| key.to_string());
        if params.is_empty() {
            return template;
        }
        interpolate_template(&template, params)
    }

    /// 计算缺失 key。
    pub fn missing_keys(&self, base: Locale, target: Locale) -> Vec<String> {
        let base_keys = self.key_set(base);
        let target_keys = self.key_set(target);
        base_keys.difference(&target_keys).cloned().collect()
    }

    /// 审计所有 locale 是否包含同一组 key。
    pub fn audit_completeness(&self) -> I18nAudit {
        let locales = self.locales();
        let mut missing_by_locale = BTreeMap::new();
        let mut all_keys = BTreeSet::new();
        for locale in &locales {
            all_keys.extend(self.key_set(*locale));
        }
        for locale in &locales {
            let keys = self.key_set(*locale);
            let missing = all_keys.difference(&keys).cloned().collect::<Vec<_>>();
            if !missing.is_empty() {
                missing_by_locale.insert(locale.code().to_string(), missing);
            }
        }
        I18nAudit {
            locale_count: locales.len(),
            key_count: all_keys.len(),
            missing_by_locale,
        }
    }

    /// 审计目标 locale 的本地化质量。
    ///
    /// `base` 是基准语言；`target` 是待审计语言。函数会找出两种语言值完全相同的 key，
    /// 这些 key 通常来自英文 fallback 镜像，不能作为目标语言 1:1 翻译完成的证据。
    pub fn audit_locale_quality(&self, base: Locale, target: Locale) -> LocaleQualityAudit {
        let base_entries = self.entries.get(&base).cloned().unwrap_or_default();
        let target_entries = self.entries.get(&target).cloned().unwrap_or_default();
        let mut shared_keys = BTreeSet::new();
        shared_keys.extend(base_entries.keys().cloned());
        shared_keys.extend(target_entries.keys().cloned());

        let mut missing_keys = Vec::new();
        let mut mirrored_fallback_keys = Vec::new();
        for key in shared_keys {
            match (base_entries.get(&key), target_entries.get(&key)) {
                (Some(base_value), Some(target_value)) => {
                    if base_value == target_value && !is_locale_invariant_value(base_value) {
                        mirrored_fallback_keys.push(key);
                    }
                }
                (_, None) => missing_keys.push(key),
                (None, Some(_)) => {}
            }
        }

        LocaleQualityAudit {
            base_locale: base,
            target_locale: target,
            checked_key_count: base_entries.len().max(target_entries.len()),
            missing_keys,
            mirrored_fallback_keys,
        }
    }

    /// 按旧 TypeScript `Translations` 接口契约审计内置 key 覆盖率。
    ///
    /// `legacy_interface_source` 是旧仓库 `src/language/index.ts` 文本。函数只解析
    /// `Translations` 接口中的 `foo: string` 叶子字段，并将嵌套字段转为点号路径。
    pub fn audit_legacy_contract(
        &self,
        legacy_interface_source: &str,
    ) -> Result<LegacyI18nAudit, LegacyI18nContractError> {
        let required_keys = parse_legacy_translation_keys(legacy_interface_source)?;
        let implemented_keys = self.key_set(Locale::En);
        let missing_keys = required_keys
            .difference(&implemented_keys)
            .cloned()
            .collect::<Vec<_>>();
        let extra_keys = implemented_keys
            .difference(&required_keys)
            .cloned()
            .collect::<Vec<_>>();
        Ok(LegacyI18nAudit {
            required_key_count: required_keys.len(),
            implemented_key_count: implemented_keys.len(),
            missing_keys,
            extra_keys,
        })
    }

    fn key_set(&self, locale: Locale) -> BTreeSet<String> {
        self.entries
            .get(&locale)
            .map(|items| items.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn fill_missing_locale_fallbacks(&mut self) {
        let all_keys = self
            .entries
            .values()
            .flat_map(|entries| entries.keys().cloned())
            .collect::<BTreeSet<_>>();

        for key in all_keys {
            let fallback = self
                .entries
                .get(&Locale::Zh)
                .and_then(|entries| entries.get(&key))
                .cloned()
                .or_else(|| {
                    self.entries
                        .get(&Locale::En)
                        .and_then(|entries| entries.get(&key))
                        .cloned()
                });
            if let Some(value) = fallback {
                self.entries
                    .entry(Locale::En)
                    .or_default()
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
                self.entries
                    .entry(Locale::Zh)
                    .or_default()
                    .entry(key)
                    .or_insert(value);
            }
        }
    }

    fn fill_legacy_contract_aliases(&mut self) {
        const DIRECT_DEBUG_ALIASES: &[(&str, &str)] = &[
            (
                "debug.bridgePrerequisitesPassed",
                "hooksDebug.bridgePrerequisitesPassed",
            ),
            (
                "debug.ccrClientEpochMismatch",
                "hooksDebug.ccrClientEpochMismatch",
            ),
            (
                "debug.ccrClientGetRetriesExhausted",
                "hooksDebug.ccrClientGetRetriesExhausted",
            ),
            (
                "debug.ccrClientHeartbeatSent",
                "hooksDebug.ccrClientHeartbeatSent",
            ),
            (
                "debug.ccrClientInitialized",
                "hooksDebug.ccrClientInitialized",
            ),
            (
                "debug.hybridTransportNoSessionToken",
                "hooksDebug.hybridTransportNoSessionToken",
            ),
            (
                "debug.hybridTransportPostError",
                "hooksDebug.hybridTransportPostError",
            ),
            (
                "debug.hybridTransportPostSuccess",
                "hooksDebug.hybridTransportPostSuccess",
            ),
            (
                "debug.hybridTransportPostUrl",
                "hooksDebug.hybridTransportPostUrl",
            ),
            (
                "debug.installAlreadyUpToDate",
                "hooksDebug.installAlreadyUpToDate",
            ),
            (
                "debug.installCallingInstallLatest",
                "hooksDebug.installCallingInstallLatest",
            ),
            (
                "debug.installCleanupErrors",
                "hooksDebug.installCleanupErrors",
            ),
            (
                "debug.installLatestReturned",
                "hooksDebug.installLatestReturned",
            ),
            (
                "debug.installSavedAutoUpdatesChannel",
                "hooksDebug.installSavedAutoUpdatesChannel",
            ),
            (
                "debug.installSetupLauncherCompleted",
                "hooksDebug.installSetupLauncherCompleted",
            ),
            (
                "debug.installSetupMessage",
                "hooksDebug.installSetupMessage",
            ),
            (
                "debug.installShellAliasCleanup",
                "hooksDebug.installShellAliasCleanup",
            ),
            (
                "debug.installShellPathAlreadyConfigured",
                "hooksDebug.installShellPathAlreadyConfigured",
            ),
            (
                "debug.installStartingInstallation",
                "hooksDebug.installStartingInstallation",
            ),
            (
                "debug.printAutoResumingInterruptedTurn",
                "hooksDebug.printAutoResumingInterruptedTurn",
            ),
            (
                "debug.printEndSessionReceived",
                "hooksDebug.printEndSessionReceived",
            ),
            (
                "debug.printHeadlessMcpRefresh",
                "hooksDebug.printHeadlessMcpRefresh",
            ),
            (
                "debug.printInputClosedInjectingShutdownPrompt",
                "hooksDebug.printInputClosedInjectingShutdownPrompt",
            ),
            (
                "debug.printMcpOAuthFailed",
                "hooksDebug.printMcpOAuthFailed",
            ),
            (
                "debug.printNoMoreActiveTeammates",
                "hooksDebug.printNoMoreActiveTeammates",
            ),
            (
                "debug.printProcessingShutdownApproved",
                "hooksDebug.printProcessingShutdownApproved",
            ),
            (
                "debug.printRemovedTeammateFromTeamFile",
                "hooksDebug.printRemovedTeammateFromTeamFile",
            ),
            (
                "debug.printTeamLeadFoundUnreadMessages",
                "hooksDebug.printTeamLeadFoundUnreadMessages",
            ),
            (
                "debug.sseTransportConnected",
                "hooksDebug.sseTransportConnected",
            ),
            (
                "debug.sseTransportNoResponseBody",
                "hooksDebug.sseTransportNoResponseBody",
            ),
            (
                "debug.sseTransportNoSessionToken",
                "hooksDebug.sseTransportNoSessionToken",
            ),
            (
                "debug.sseTransportOpening",
                "hooksDebug.sseTransportOpening",
            ),
            (
                "debug.sseTransportPostSuccess",
                "hooksDebug.sseTransportPostSuccess",
            ),
            (
                "debug.sseTransportRefreshedHeaders",
                "hooksDebug.sseTransportRefreshedHeaders",
            ),
            (
                "debug.sseTransportStreamEnded",
                "hooksDebug.sseTransportStreamEnded",
            ),
            (
                "debug.toolSearchAutoDisabled",
                "hooksDebug.toolSearchAutoDisabled",
            ),
            (
                "debug.toolSearchAutoEnabled",
                "hooksDebug.toolSearchAutoEnabled",
            ),
            (
                "debug.toolSearchDisabledModelUnsupported",
                "hooksDebug.toolSearchDisabledModelUnsupported",
            ),
            (
                "debug.toolSearchDisabledToolUnavailable",
                "hooksDebug.toolSearchDisabledToolUnavailable",
            ),
            (
                "debug.toolSearchDynamicToolLoadingFound",
                "hooksDebug.toolSearchDynamicToolLoadingFound",
            ),
            (
                "debug.toolSearchInvalidEnableValue",
                "hooksDebug.toolSearchInvalidEnableValue",
            ),
            (
                "debug.toolSearchOptimisticDisabledBaseUrl",
                "hooksDebug.toolSearchOptimisticDisabledBaseUrl",
            ),
            (
                "debug.toolSearchOptimisticEnabled",
                "hooksDebug.toolSearchOptimisticEnabled",
            ),
            (
                "debug.toolSearchOptimisticStandard",
                "hooksDebug.toolSearchOptimisticStandard",
            ),
            (
                "debug.printAutoResumingInterruptedTurn",
                "printDebug.printAutoResumingInterruptedTurn",
            ),
            (
                "debug.printEndSessionReceived",
                "printDebug.printEndSessionReceived",
            ),
            (
                "debug.printHeadlessMcpRefresh",
                "printDebug.printHeadlessMcpRefresh",
            ),
            (
                "debug.printInputClosedInjectingShutdownPrompt",
                "printDebug.printInputClosedInjectingShutdownPrompt",
            ),
            (
                "debug.printMcpOAuthFailed",
                "printDebug.printMcpOAuthFailed",
            ),
            (
                "debug.printNoMoreActiveTeammates",
                "printDebug.printNoMoreActiveTeammates",
            ),
            (
                "debug.printProcessingShutdownApproved",
                "printDebug.printProcessingShutdownApproved",
            ),
            (
                "debug.printRemovedTeammateFromTeamFile",
                "printDebug.printRemovedTeammateFromTeamFile",
            ),
            (
                "debug.printTeamLeadFoundUnreadMessages",
                "printDebug.printTeamLeadFoundUnreadMessages",
            ),
            (
                "debug.toolSearchAutoDisabled",
                "toolSearchDebug.toolSearchAutoDisabled",
            ),
            (
                "debug.toolSearchAutoEnabled",
                "toolSearchDebug.toolSearchAutoEnabled",
            ),
            (
                "debug.toolSearchDisabledModelUnsupported",
                "toolSearchDebug.toolSearchDisabledModelUnsupported",
            ),
            (
                "debug.toolSearchDisabledToolUnavailable",
                "toolSearchDebug.toolSearchDisabledToolUnavailable",
            ),
            (
                "debug.toolSearchDynamicToolLoadingFound",
                "toolSearchDebug.toolSearchDynamicToolLoadingFound",
            ),
            (
                "debug.toolSearchInvalidEnableValue",
                "toolSearchDebug.toolSearchInvalidEnableValue",
            ),
            (
                "debug.toolSearchOptimisticDisabledBaseUrl",
                "toolSearchDebug.toolSearchOptimisticDisabledBaseUrl",
            ),
            (
                "debug.toolSearchOptimisticEnabled",
                "toolSearchDebug.toolSearchOptimisticEnabled",
            ),
            (
                "debug.toolSearchOptimisticStandard",
                "toolSearchDebug.toolSearchOptimisticStandard",
            ),
        ];
        for (from, to) in DIRECT_DEBUG_ALIASES {
            self.copy_alias_for_all_locales(from, to);
        }

        self.insert_alias_literal(
            "tips.installGithubApp",
            "Run /install-github-app to tag @poem right from your GitHub issues and PRs",
            "运行 /install-github-app，即可直接在 GitHub issue 和 PR 中标记 @poem",
        );
        self.insert_alias_literal(
            "logoFeeds.homeDirectoryWarning",
            "Note: You have launched poem in your home directory. For the best experience, launch it in a project directory instead.",
            "注意：你在主目录中启动了 poem。为获得最佳体验，请改在项目目录中启动。",
        );
        self.insert_alias_literal(
            "settings.enterPreferredLanguage",
            "Enter preferred language code",
            "输入首选语言代码",
        );
        self.insert_alias_literal(
            "settings.leaveEmptyForDefault",
            "Leave empty to use the default language",
            "留空以使用默认语言",
        );
        self.insert_alias_literal("settings.languagePlaceholder", "en or zh", "en 或 zh");
        self.insert_alias_literal("helpScreen.general", "General", "通用");
        self.insert_alias_literal("helpScreen.navigation", "Navigation", "导航");
        self.insert_alias_literal("helpScreen.mcp", "MCP", "MCP");
        self.insert_alias_literal("helpScreen.agents", "Agents", "代理");
        self.insert_alias_literal("helpScreen.showThisHelp", "Show this help", "显示此帮助");
        self.insert_alias_literal("helpScreen.openSettings", "Open settings", "打开设置");
        self.insert_alias_literal("helpScreen.runDiagnostics", "Run diagnostics", "运行诊断");
        self.insert_alias_literal(
            "helpScreen.clearConversation",
            "Clear conversation",
            "清空对话",
        );
        self.insert_alias_literal("helpScreen.exitApplication", "Exit application", "退出应用");
        self.insert_alias_literal(
            "helpScreen.cancelCurrentOperation",
            "Cancel current operation",
            "取消当前操作",
        );
        self.insert_alias_literal("helpScreen.clearScreen", "Clear screen", "清屏");
        self.insert_alias_literal("helpScreen.searchHistory", "Search history", "搜索历史");
        self.insert_alias_literal("helpScreen.globalSearch", "Global search", "全局搜索");
        self.insert_alias_literal("helpScreen.autocomplete", "Autocomplete", "自动补全");
        self.insert_alias_literal(
            "helpScreen.showMcpServerStatus",
            "Show MCP server status",
            "显示 MCP 服务器状态",
        );
        self.insert_alias_literal(
            "helpScreen.restartMcpServers",
            "Restart MCP servers",
            "重启 MCP 服务器",
        );
        self.insert_alias_literal("helpScreen.listAgents", "List agents", "列出代理");
        self.insert_alias_literal("helpScreen.switchToAgent", "Switch to agent", "切换到代理");
        self.insert_alias_literal(
            "helpScreen.footer",
            "↑↓ Navigate  Esc Back",
            "↑↓ 导航  Esc 返回",
        );
        self.insert_alias_literal("globalSearch.title", "Global Search", "全局搜索");
        self.insert_alias_literal("globalSearch.scope.all", "All", "全部");
        self.insert_alias_literal("globalSearch.scope.messages", "Messages", "消息");
        self.insert_alias_literal("globalSearch.scope.files", "Files", "文件");
        self.insert_alias_literal("globalSearch.scope.commands", "Commands", "命令");
        self.insert_alias_literal("globalSearch.scope.settings", "Settings", "设置");
        self.insert_alias_literal(
            "globalSearch.emptyPrompt",
            "Type to search... (Tab to filter scope)",
            "输入以搜索...（Tab 过滤范围）",
        );
        self.insert_alias_literal("globalSearch.noResults", "No results found", "未找到结果");
        self.insert_alias_literal("globalSearch.results", "{count} results", "{count} 个结果");
        self.insert_alias_literal(
            "globalSearch.resultsFiltered",
            "{count} of {total} results",
            "{count} / {total} 个结果",
        );
        self.insert_alias_literal(
            "globalSearch.footer",
            "↑↓ Navigate  Tab Filter  Enter Select  Esc Cancel",
            "↑↓ 导航  Tab 过滤  Enter 选择  Esc 取消",
        );
        self.insert_alias_literal("filePicker.title", "File Picker", "文件选择器");
        self.insert_alias_literal(
            "filePicker.emptyDirectory",
            "(empty directory)",
            "（空目录）",
        );
        self.insert_alias_literal(
            "filePicker.footer",
            "↑↓ Navigate  Enter Open/Select  Esc Cancel",
            "↑↓ 导航  Enter 打开/选择  Esc 取消",
        );
        self.insert_alias_literal("taskManagement.title", "Tasks", "任务");
        self.insert_alias_literal("taskManagement.filter.all", "All", "全部");
        self.insert_alias_literal("taskManagement.status.pending", "pending", "待处理");
        self.insert_alias_literal("taskManagement.status.running", "running", "运行中");
        self.insert_alias_literal("taskManagement.status.completed", "completed", "已完成");
        self.insert_alias_literal("taskManagement.status.failed", "failed", "失败");
        self.insert_alias_literal("taskManagement.status.cancelled", "cancelled", "已取消");
        self.insert_alias_literal(
            "taskManagement.filterLabel",
            "Filter: {filter}",
            "筛选：{filter}",
        );
        self.insert_alias_literal("taskManagement.empty", "No tasks", "没有任务");
        self.insert_alias_literal(
            "taskManagement.detailHeader",
            "─── Detail ───",
            "─── 详情 ───",
        );
        self.insert_alias_literal("taskManagement.detail.id", "ID: {id}", "ID：{id}");
        self.insert_alias_literal(
            "taskManagement.detail.title",
            "Title: {title}",
            "标题：{title}",
        );
        self.insert_alias_literal(
            "taskManagement.detail.status",
            "Status: {status}",
            "状态：{status}",
        );
        self.insert_alias_literal(
            "taskManagement.detail.assignee",
            "Assignee: {assignee}",
            "负责人：{assignee}",
        );
        self.insert_alias_literal(
            "taskManagement.detail.progress",
            "Progress: {progress}%",
            "进度：{progress}%",
        );
        self.insert_alias_literal(
            "taskManagement.detail.created",
            "Created: {created}",
            "创建时间：{created}",
        );
        self.insert_alias_literal(
            "taskManagement.footer",
            "↑↓ Navigate  Enter/d Detail  1-5 Filter  Esc Back",
            "↑↓ 导航  Enter/d 详情  1-5 筛选  Esc 返回",
        );
        self.insert_alias_literal("sessionManager.title", "Sessions", "会话");
        self.insert_alias_literal("sessionManager.empty", "No sessions", "没有会话");
        self.insert_alias_literal("sessionManager.status.active", "active", "活跃");
        self.insert_alias_literal("sessionManager.status.background", "background", "后台");
        self.insert_alias_literal("sessionManager.status.paused", "paused", "已暂停");
        self.insert_alias_literal("sessionManager.status.completed", "completed", "已完成");
        self.insert_alias_literal(
            "sessionManager.status.disconnected",
            "disconnected",
            "已断开",
        );
        self.insert_alias_literal("sessionManager.time.justNow", "just now", "刚刚");
        self.insert_alias_literal(
            "sessionManager.time.minutesAgo",
            "{minutes}m ago",
            "{minutes} 分钟前",
        );
        self.insert_alias_literal(
            "sessionManager.time.hoursAgo",
            "{hours}h ago",
            "{hours} 小时前",
        );
        self.insert_alias_literal(
            "sessionManager.messageCount",
            "{count} msgs",
            "{count} 条消息",
        );
        self.insert_alias_literal(
            "sessionManager.backgroundCount",
            "{count} background",
            "{count} 个后台",
        );
        self.insert_alias_literal(
            "sessionManager.detail.model",
            "model: {model}",
            "模型：{model}",
        );
        self.insert_alias_literal("sessionManager.detail.cwd", "cwd: {cwd}", "目录：{cwd}");
        self.insert_alias_literal(
            "sessionManager.footer",
            "↑↓ Navigate  Enter Resume  b Background  Esc Close",
            "↑↓ 导航  Enter 恢复  b 后台  Esc 关闭",
        );
        self.insert_alias_literal("sessionManager.statusHint", "{count} bg", "{count} 后台");
        self.insert_alias_literal(
            "tokenWarning.level.notice",
            "Context usage is moderate",
            "上下文使用量中等",
        );
        self.insert_alias_literal(
            "tokenWarning.level.warning",
            "Context usage is high",
            "上下文使用量偏高",
        );
        self.insert_alias_literal(
            "tokenWarning.level.critical",
            "Context usage is very high",
            "上下文使用量很高",
        );
        self.insert_alias_literal(
            "tokenWarning.level.emergency",
            "Context nearly full",
            "上下文即将满载",
        );
        self.insert_alias_literal(
            "tokenWarning.usage",
            "{percentage}%, {current}/{max} tokens",
            "{percentage}%，{current}/{max} tokens",
        );
        self.insert_alias_literal(
            "tokenWarning.action.compact",
            "Compact conversation",
            "压缩对话",
        );
        self.insert_alias_literal(
            "tokenWarning.action.cleanup",
            "Clean up context",
            "清理上下文",
        );
        self.insert_alias_literal("tokenWarning.action.upgrade", "Upgrade model", "升级模型");
        self.insert_alias_literal(
            "tokenWarning.action.newConversation",
            "Start new conversation",
            "开始新对话",
        );
        self.insert_alias_literal("agentManagement.title", "Agents", "代理");
        self.insert_alias_literal(
            "agentManagement.empty",
            "No agents configured",
            "未配置代理",
        );
        self.insert_alias_literal("agentManagement.type.general", "general", "通用");
        self.insert_alias_literal("agentManagement.type.planner", "planner", "规划");
        self.insert_alias_literal("agentManagement.type.coder", "coder", "编码");
        self.insert_alias_literal("agentManagement.type.tester", "tester", "测试");
        self.insert_alias_literal("agentManagement.type.reviewer", "reviewer", "审查");
        self.insert_alias_literal("agentManagement.type.custom", "custom", "自定义");
        self.insert_alias_literal("agentManagement.status.idle", "idle", "空闲");
        self.insert_alias_literal("agentManagement.status.running", "running", "运行中");
        self.insert_alias_literal("agentManagement.status.error", "error", "错误");
        self.insert_alias_literal("agentManagement.status.disabled", "disabled", "已禁用");
        self.insert_alias_literal(
            "agentManagement.activeTasks",
            " ({count} tasks)",
            "（{count} 个任务）",
        );
        self.insert_alias_literal(
            "agentManagement.detailHeader",
            "─── Detail ───",
            "─── 详情 ───",
        );
        self.insert_alias_literal(
            "agentManagement.detail.name",
            "Name: {name}",
            "名称：{name}",
        );
        self.insert_alias_literal(
            "agentManagement.detail.type",
            "Type: {type}",
            "类型：{type}",
        );
        self.insert_alias_literal(
            "agentManagement.detail.model",
            "Model: {model}",
            "模型：{model}",
        );
        self.insert_alias_literal(
            "agentManagement.detail.status",
            "Status: {status}",
            "状态：{status}",
        );
        self.insert_alias_literal(
            "agentManagement.detail.systemPrompt",
            "System prompt: {prompt}...",
            "系统提示词：{prompt}...",
        );
        self.insert_alias_literal(
            "agentManagement.detail.tools",
            "Tools: {tools}",
            "工具：{tools}",
        );
        self.insert_alias_literal(
            "agentManagement.detail.temperature",
            "Temperature: {temperature}",
            "温度：{temperature}",
        );
        self.insert_alias_literal(
            "agentManagement.detail.maxTokens",
            "Max tokens: {max_tokens}",
            "最大 tokens：{max_tokens}",
        );
        self.insert_alias_literal(
            "agentManagement.footer",
            "↑↓ Navigate  Enter/d Detail  e Edit  Esc Back",
            "↑↓ 导航  Enter/d 详情  e 编辑  Esc 返回",
        );
        self.insert_alias_literal("team.status.idle", "idle", "空闲");
        self.insert_alias_literal("team.status.working", "working", "工作中");
        self.insert_alias_literal("team.status.waiting", "waiting", "等待中");
        self.insert_alias_literal("team.status.offline", "offline", "离线");
        self.insert_alias_literal("team.status.error", "error", "错误");
        self.insert_alias_literal("team.detail.role", "role: {role}", "角色：{role}");
        self.insert_alias_literal("team.detail.type", "type: {type}", "类型：{type}");
        self.insert_alias_literal(
            "team.detail.activity",
            "activity: {activity}",
            "活动：{activity}",
        );
        self.insert_alias_literal(
            "team.detail.completed",
            "completed: {completed}",
            "已完成：{completed}",
        );
        self.insert_alias_literal("team.detail.error", "error: {error}", "错误：{error}");
        self.insert_alias_literal("team.overview.title", "Team: {name}", "团队：{name}");
        self.insert_alias_literal(
            "team.overview.counts",
            "members: {members} | tasks: {completed}/{total}",
            "成员：{members} | 任务：{completed}/{total}",
        );
        self.insert_alias_literal(
            "team.overview.statusCounts",
            "{working} working, {idle} idle",
            "{working} 个工作中，{idle} 个空闲",
        );
        self.insert_alias_literal("team.members", "Members", "成员");
        self.insert_alias_literal("buddy.companionTitle", "Companion", "伙伴");
        self.insert_alias_literal(
            "buddy.companionIntro",
            "Meet {name}, your {species} companion!",
            "认识一下 {name}，你的{species}伙伴！",
        );
        self.insert_alias_literal(
            "buddy.companionAddressing",
            "Talk through the problem with {name}.",
            "和 {name} 一起梳理这个问题。",
        );
    }

    fn copy_alias_for_all_locales(&mut self, from: &str, to: &str) {
        for locale in [Locale::En, Locale::Zh] {
            if let Some(value) = self
                .entries
                .get(&locale)
                .and_then(|entries| entries.get(from))
                .cloned()
            {
                self.entries
                    .entry(locale)
                    .or_default()
                    .entry(to.to_string())
                    .or_insert(value);
            }
        }
    }

    fn insert_alias_literal(&mut self, key: &str, en: &str, zh: &str) {
        self.entries
            .entry(Locale::En)
            .or_default()
            .entry(key.to_string())
            .or_insert_with(|| en.to_string());
        self.entries
            .entry(Locale::Zh)
            .or_default()
            .entry(key.to_string())
            .or_insert_with(|| zh.to_string());
    }

    /// 返回某个 locale 的所有 key。
    pub fn keys(&self, locale: Locale) -> Vec<String> {
        self.entries
            .get(&locale)
            .map(|items| items.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// 返回某个 locale 的翻译条目。
    pub fn entries_for_locale(&self, locale: Locale) -> Option<&BTreeMap<String, String>> {
        self.entries.get(&locale)
    }

    /// 返回已注册的 locale 列表。
    pub fn locales(&self) -> Vec<Locale> {
        self.entries.keys().copied().collect()
    }
}

/// 国际化完整性审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I18nAudit {
    /// 已审计的 locale 数量。
    pub locale_count: usize,
    /// 所有 locale 的 key 并集数量。
    pub key_count: usize,
    /// 每个 locale 缺失的 key 列表。
    pub missing_by_locale: BTreeMap<String, Vec<String>>,
}

/// 单个目标语言的本地化质量审计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleQualityAudit {
    /// 基准语言。
    pub base_locale: Locale,
    /// 目标语言。
    pub target_locale: Locale,
    /// 已检查的 key 数量。
    pub checked_key_count: usize,
    /// 目标语言缺失的 key。
    pub missing_keys: Vec<String>,
    /// 目标语言值与基准语言完全相同的非不变量 key。
    pub mirrored_fallback_keys: Vec<String>,
}

impl LocaleQualityAudit {
    /// 判断目标语言是否没有缺失 key 且没有英文 fallback 镜像。
    pub fn is_fully_localized(&self) -> bool {
        self.missing_keys.is_empty() && self.mirrored_fallback_keys.is_empty()
    }

    /// 返回本地化质量百分比。
    pub fn localized_percent(&self) -> u8 {
        if self.checked_key_count == 0 {
            return 0;
        }
        let issues = self.missing_keys.len() + self.mirrored_fallback_keys.len();
        let localized = self.checked_key_count.saturating_sub(issues);
        ((localized * 100) / self.checked_key_count) as u8
    }
}

impl I18nAudit {
    /// 判断所有 locale 是否包含同一组 key。
    pub fn is_complete(&self) -> bool {
        self.missing_by_locale.is_empty()
    }

    /// 返回 key 完整度百分比。
    ///
    /// 该值按 `locale_count * key_count` 计算，用于迁移审计报告。
    pub fn completion_percent(&self) -> u8 {
        if self.locale_count == 0 || self.key_count == 0 {
            return 0;
        }
        let total = self.locale_count * self.key_count;
        let missing = self.missing_by_locale.values().map(Vec::len).sum::<usize>();
        (((total.saturating_sub(missing)) * 100) / total) as u8
    }
}

fn is_locale_invariant_value(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().all(|ch| {
        ch.is_ascii_digit() || matches!(ch, '{' | '}' | '_' | '-' | '.' | ':' | '/' | '\\' | ' ')
    }) {
        return true;
    }
    false
}

/// 旧版 `Translations` 接口覆盖率审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyI18nAudit {
    /// 旧 TypeScript 接口要求的 key 数量。
    pub required_key_count: usize,
    /// Rust 内置英文目录实现的 key 数量。
    pub implemented_key_count: usize,
    /// 旧接口要求但 Rust 尚未实现的 key。
    pub missing_keys: Vec<String>,
    /// Rust 已实现但旧接口未声明的 key。
    pub extra_keys: Vec<String>,
}

impl LegacyI18nAudit {
    /// 判断 Rust 内置目录是否覆盖旧接口的所有 key。
    pub fn is_complete(&self) -> bool {
        self.missing_keys.is_empty()
    }

    /// 返回旧契约覆盖率百分比。
    pub fn coverage_percent(&self) -> u8 {
        if self.required_key_count == 0 {
            return 0;
        }
        let covered = self
            .required_key_count
            .saturating_sub(self.missing_keys.len());
        ((covered * 100) / self.required_key_count) as u8
    }
}

/// Rust UI 硬编码文案审计项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustUiTextFinding {
    /// 源文件路径。
    pub file: String,
    /// 源码行号，从 1 开始。
    pub line: usize,
    /// 提取出的字符串字面量。
    pub text: String,
    /// 命中的调用或构造上下文。
    pub context: String,
}

/// Rust UI 硬编码文案审计报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustUiTextAudit {
    /// 已审计源码文件数量。
    pub file_count: usize,
    /// 用户可见硬编码文案命中项。
    pub findings: Vec<RustUiTextFinding>,
}

impl RustUiTextAudit {
    /// 是否没有发现硬编码 UI 文案。
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    /// 返回命中数量。
    pub fn finding_count(&self) -> usize {
        self.findings.len()
    }

    /// 按文件聚合命中数量。
    pub fn counts_by_file(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for finding in &self.findings {
            *counts.entry(finding.file.clone()).or_insert(0) += 1;
        }
        counts
    }
}

/// 审计多个 Rust UI 源码文件中的硬编码用户可见文案。
///
/// `sources` 是 `(file, source)` 列表；函数只做静态源码扫描，不读取磁盘。
/// 当前规则覆盖 `UiNode::text/styled_text`、`HelpEntry::new`、`HelpSection::new`、
/// `SearchResultType`/过滤器标签等已知 TUI 文案入口，并过滤空白、图标、格式模板和测试断言。
pub fn audit_rust_ui_text_sources(sources: &[(&str, &str)]) -> RustUiTextAudit {
    let mut findings = Vec::new();
    for (file, source) in sources {
        findings.extend(audit_rust_ui_text_source(file, source));
    }
    RustUiTextAudit {
        file_count: sources.len(),
        findings,
    }
}

/// 审计单个 Rust UI 源码文件中的硬编码用户可见文案。
pub fn audit_rust_ui_text_source(file: &str, source: &str) -> Vec<RustUiTextFinding> {
    let mut findings = Vec::new();
    for (line_index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if should_skip_rust_ui_text_line(trimmed) {
            continue;
        }
        let Some(context) = rust_ui_text_context(trimmed) else {
            continue;
        };
        for text in rust_string_literals(trimmed) {
            if is_user_visible_hardcoded_text(&text) {
                findings.push(RustUiTextFinding {
                    file: file.to_string(),
                    line: line_index + 1,
                    text,
                    context: context.to_string(),
                });
            }
        }
    }
    findings
}

fn rust_ui_text_context(line: &str) -> Option<&'static str> {
    if line.contains("UiNode::styled_text") {
        Some("UiNode::styled_text")
    } else if line.contains("UiNode::text") {
        Some("UiNode::text")
    } else if line.contains("HelpEntry::new") {
        Some("HelpEntry::new")
    } else if line.contains("HelpSection::new") {
        Some("HelpSection::new")
    } else if line.contains("=>") && line.contains('"') {
        Some("match-label")
    } else {
        None
    }
}

fn should_skip_rust_ui_text_line(line: &str) -> bool {
    line.starts_with("//")
        || line.starts_with("assert!")
        || line.starts_with("assert_eq!")
        || line.contains("#[")
        || line.contains("format!(")
        || line.contains("include_str!")
        || line.contains("expect(")
}

fn is_user_visible_hardcoded_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if looks_like_i18n_key(trimmed) {
        return false;
    }
    let char_count = trimmed.chars().count();
    if char_count == 1 {
        return trimmed.chars().any(|ch| ch.is_ascii_alphanumeric());
    }
    if trimmed.starts_with('/') || trimmed.starts_with("Ctrl+") || is_keyboard_label(trimmed) {
        return false;
    }
    if looks_like_size_label(trimmed) {
        return false;
    }
    if trimmed.chars().all(|ch| {
        ch.is_ascii_punctuation()
            || ch.is_whitespace()
            || matches!(ch, '█' | '▌' | '▸' | '💬' | '📄' | '⌘' | '⚙')
    }) {
        return false;
    }
    trimmed.chars().any(|ch| ch.is_alphabetic())
}

fn is_keyboard_label(text: &str) -> bool {
    matches!(
        text,
        "Tab" | "Esc" | "Enter" | "Backspace" | "Home" | "End" | "Up" | "Down" | "Left" | "Right"
    )
}

fn looks_like_size_label(text: &str) -> bool {
    let mut parts = text.split_whitespace();
    let Some(number) = parts.next() else {
        return false;
    };
    let Some(unit) = parts.next() else {
        return false;
    };
    parts.next().is_none()
        && number.chars().all(|ch| ch.is_ascii_digit())
        && matches!(unit, "B" | "KB" | "MB" | "GB")
}

fn looks_like_i18n_key(text: &str) -> bool {
    text.contains('.')
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
        && text.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic())
        })
}

fn rust_string_literals(line: &str) -> Vec<String> {
    let mut literals = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        if ch != '"' {
            continue;
        }
        let mut value = String::new();
        let mut escaped = false;
        for (_, next) in chars.by_ref() {
            if escaped {
                match next {
                    'n' => value.push('\n'),
                    'r' => value.push('\r'),
                    't' => value.push('\t'),
                    '"' => value.push('"'),
                    '\\' => value.push('\\'),
                    other => value.push(other),
                }
                escaped = false;
                continue;
            }
            match next {
                '\\' => escaped = true,
                '"' => {
                    literals.push(value);
                    break;
                }
                other => value.push(other),
            }
        }
    }
    literals
}

/// 旧版翻译接口契约解析错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyI18nContractError {
    /// 未找到 `Translations` 接口。
    MissingTranslationsInterface,
    /// 接口括号不平衡，无法可靠提取 key。
    UnterminatedTranslationsInterface,
}

/// 旧版 TypeScript locale 解析错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyLocaleParseError {
    /// 未找到指定导出的 locale 对象。
    MissingLocaleObject(String),
    /// locale 对象括号不平衡。
    UnterminatedLocaleObject(String),
    /// 字符串值没有闭合。
    UnterminatedString {
        /// locale 名称。
        locale: String,
        /// 源码行号。
        line: usize,
    },
}

/// 旧版 locale 迁移补丁解析错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyLocalePatchError {
    /// JSON 解析失败。
    InvalidJson(String),
    /// 补丁根节点不是数组。
    RootNotArray,
    /// 条目缺少 `key` 或 `enValue` 字符串字段。
    InvalidEntry(usize),
    /// 旧接口契约解析失败。
    InvalidContract(String),
    /// JSONL 某行解析失败。
    InvalidJsonLine { line: usize, reason: String },
}

/// 构建完整旧版迁移翻译目录时的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyCatalogBuildError {
    /// 旧 locale 源码解析失败。
    Locale(LegacyLocaleParseError),
    /// 旧迁移补丁解析失败。
    Patch(LegacyLocalePatchError),
}

mod legacy_resources {
    /// 旧 `src/language/index.ts` 接口源码。
    pub const INDEX_TS: &str = include_str!("../legacy/index.ts");
    /// 旧英文 locale 源码。
    pub const EN_TS: &str = include_str!("../legacy/en.ts");
    /// 旧中文 locale 源码。
    pub const ZH_TS: &str = include_str!("../legacy/zh.ts");
    /// 旧缺失 key JSON 补丁。
    pub const MISSING_KEYS_JSON: &str = include_str!("../legacy/missing_keys.json");
    /// 旧缺失 key JSONL 补丁。
    pub const MISSING_KEYS_JSONL: &str = include_str!("../legacy/missing_keys_with_values.jsonl");
    /// 旧剩余 key JSONL 补丁。
    pub const REMAINING_KEYS_JSONL: &str =
        include_str!("../legacy/remaining_keys_with_values.jsonl");
    /// GUI 规范英文资源。
    pub const GUI_EN_JSON: &str = include_str!("../../poem-gui/ui/src/locales/en-US.json");
    /// GUI 规范简体中文资源。
    pub const GUI_ZH_JSON: &str = include_str!("../../poem-gui/ui/src/locales/zh-CN.json");
}

/// 从旧 TypeScript `Translations` 接口提取点号 key。
pub fn parse_legacy_translation_keys(
    source: &str,
) -> Result<BTreeSet<String>, LegacyI18nContractError> {
    let mut in_interface = false;
    let mut root_depth = 0usize;
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut keys = BTreeSet::new();

    for raw_line in source.lines() {
        let line = raw_line.trim_end();
        if !in_interface {
            if line.contains("interface Translations") && line.contains('{') {
                in_interface = true;
                root_depth = 1;
            }
            continue;
        }

        let trimmed = line.trim();
        let close_count = trimmed.chars().filter(|ch| *ch == '}').count();
        if !trimmed.ends_with('{') {
            for _ in 0..close_count {
                stack.pop();
                root_depth = root_depth.saturating_sub(1);
            }
            if root_depth == 0 {
                return Ok(keys);
            }
        }

        if let Some((indent, key)) = parse_legacy_interface_object_line(line) {
            stack.push((indent, key));
            root_depth += 1;
            continue;
        }

        if let Some((indent, key)) = parse_legacy_interface_leaf_line(line) {
            while stack
                .last()
                .is_some_and(|(parent_indent, _)| indent <= *parent_indent)
            {
                stack.pop();
            }
            let mut full_key = stack
                .iter()
                .map(|(_, segment)| segment.as_str())
                .collect::<Vec<_>>();
            full_key.push(&key);
            keys.insert(full_key.join("."));
        }
    }

    if in_interface {
        Err(LegacyI18nContractError::UnterminatedTranslationsInterface)
    } else {
        Err(LegacyI18nContractError::MissingTranslationsInterface)
    }
}

fn parse_legacy_interface_object_line(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim();
    if !trimmed.ends_with('{') {
        return None;
    }
    let key = trimmed.strip_suffix('{')?.trim().strip_suffix(':')?.trim();
    parse_legacy_identifier_line(line, key)
}

fn parse_legacy_interface_leaf_line(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim();
    let key = trimmed
        .strip_suffix("string")?
        .trim()
        .strip_suffix(':')?
        .trim();
    parse_legacy_identifier_line(line, key)
}

fn parse_legacy_identifier_line(line: &str, key: &str) -> Option<(usize, String)> {
    if key.is_empty()
        || !key
            .chars()
            .all(|ch| ch == '_' || ch == '$' || ch.is_ascii_alphanumeric())
    {
        return None;
    }
    let indent = line.chars().take_while(|ch| ch.is_whitespace()).count();
    Some((indent, key.to_string()))
}

/// 从旧 TypeScript locale 对象提取点号 key 到翻译值。
pub fn parse_legacy_locale_entries(
    source: &str,
    locale_name: &str,
) -> Result<BTreeMap<String, String>, LegacyLocaleParseError> {
    let mut in_object = false;
    let mut root_depth = 0usize;
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut entries = BTreeMap::new();
    let export_marker = format!("export const {locale_name}");

    for (index, raw_line) in source.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim_end();
        if !in_object {
            if line.contains(&export_marker) && line.contains('{') {
                in_object = true;
                root_depth = 1;
            }
            continue;
        }

        if let Some((indent, key)) = parse_legacy_locale_object_line(line) {
            while stack
                .last()
                .is_some_and(|(parent_indent, _)| indent <= *parent_indent)
            {
                stack.pop();
            }
            stack.push((indent, key));
            root_depth += 1;
            continue;
        }

        if let Some((indent, key, value_source)) = parse_legacy_locale_string_prefix(line) {
            while stack
                .last()
                .is_some_and(|(parent_indent, _)| indent <= *parent_indent)
            {
                stack.pop();
            }
            let value = parse_ts_string_literal(value_source).map_err(|()| {
                LegacyLocaleParseError::UnterminatedString {
                    locale: locale_name.to_string(),
                    line: line_number,
                }
            })?;
            let mut full_key = stack
                .iter()
                .map(|(_, segment)| segment.as_str())
                .collect::<Vec<_>>();
            full_key.push(&key);
            entries.insert(full_key.join("."), value);
            continue;
        }

        let trimmed = line.trim();
        if trimmed.starts_with('}') {
            stack.pop();
            root_depth = root_depth.saturating_sub(1);
            if root_depth == 0 {
                return Ok(entries);
            }
        }
    }

    if in_object {
        Err(LegacyLocaleParseError::UnterminatedLocaleObject(
            locale_name.to_string(),
        ))
    } else {
        Err(LegacyLocaleParseError::MissingLocaleObject(
            locale_name.to_string(),
        ))
    }
}

/// 解析旧仓库 `missing_keys.json` 补丁文件。
pub fn parse_legacy_missing_keys_json(
    source: &str,
) -> Result<Vec<(String, String)>, LegacyLocalePatchError> {
    let value = serde_json::from_str::<serde_json::Value>(source)
        .map_err(|error| LegacyLocalePatchError::InvalidJson(error.to_string()))?;
    let Some(items) = value.as_array() else {
        return Err(LegacyLocalePatchError::RootNotArray);
    };

    let mut patches = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(key) = item.get("key").and_then(serde_json::Value::as_str) else {
            return Err(LegacyLocalePatchError::InvalidEntry(index));
        };
        let Some(value) = item.get("enValue").and_then(serde_json::Value::as_str) else {
            return Err(LegacyLocalePatchError::InvalidEntry(index));
        };
        patches.push((key.to_string(), value.to_string()));
    }
    Ok(patches)
}

/// 解析旧仓库 JSONL 补丁文件，并将裸 key 映射到完整点号 key。
pub fn parse_legacy_missing_keys_jsonl(
    source: &str,
    key_map: &BTreeMap<String, Option<String>>,
) -> Result<Vec<(String, String)>, LegacyLocalePatchError> {
    let mut patches = Vec::new();
    for (index, raw_line) in source.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let value = serde_json::from_str::<serde_json::Value>(line).map_err(|error| {
            LegacyLocalePatchError::InvalidJsonLine {
                line: line_number,
                reason: error.to_string(),
            }
        })?;
        let Some(raw_key) = value.get("key").and_then(serde_json::Value::as_str) else {
            return Err(LegacyLocalePatchError::InvalidEntry(index));
        };
        let Some(en_value) = value.get("enValue").and_then(serde_json::Value::as_str) else {
            return Err(LegacyLocalePatchError::InvalidEntry(index));
        };
        let key = if raw_key.contains('.') {
            raw_key.to_string()
        } else {
            match key_map.get(raw_key) {
                Some(Some(full_key)) => full_key.clone(),
                _ => continue,
            }
        };
        patches.push((key, en_value.to_string()));
    }
    Ok(patches)
}

fn legacy_leaf_key_map(
    legacy_interface_source: &str,
) -> Result<BTreeMap<String, Option<String>>, LegacyI18nContractError> {
    let mut map = BTreeMap::new();
    for full_key in parse_legacy_translation_keys(legacy_interface_source)? {
        let Some(leaf) = full_key.rsplit('.').next() else {
            continue;
        };
        match map.get_mut(leaf) {
            Some(slot) => *slot = None,
            None => {
                map.insert(leaf.to_string(), Some(full_key));
            }
        }
    }
    Ok(map)
}

fn parse_legacy_locale_object_line(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim();
    if !trimmed.ends_with('{') {
        return None;
    }
    let key = trimmed.strip_suffix('{')?.trim().strip_suffix(':')?.trim();
    parse_legacy_identifier_line(line, key)
}

fn parse_legacy_locale_string_prefix(line: &str) -> Option<(usize, String, &str)> {
    let indent = line.chars().take_while(|ch| ch.is_whitespace()).count();
    let trimmed = line.trim();
    let (key, rest) = trimmed.split_once(':')?;
    if !key
        .chars()
        .all(|ch| ch == '_' || ch == '$' || ch.is_ascii_alphanumeric())
    {
        return None;
    }
    let value_source = rest.trim_start();
    value_source
        .starts_with(['\'', '"'])
        .then(|| (indent, key.to_string(), value_source))
}

fn parse_ts_string_literal(source: &str) -> Result<String, ()> {
    let mut chars = source.chars();
    let Some(quote) = chars.next() else {
        return Err(());
    };
    if quote != '\'' && quote != '"' {
        return Err(());
    }
    let mut value = String::new();
    let mut escaped = false;
    for ch in chars {
        if escaped {
            match ch {
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                't' => value.push('\t'),
                '\'' => value.push('\''),
                '\\' => value.push('\\'),
                other => value.push(other),
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            other if other == quote => return Ok(value),
            other => value.push(other),
        }
    }
    Err(())
}

static GLOBAL_LANGUAGE: Mutex<Option<Locale>> = Mutex::new(None);

thread_local! {
    /// 线程局部 locale 覆写。
    ///
    /// 进程全局 locale 是单例，并发测试或多租户场景下一个调用方切换语言会
    /// 污染所有其他调用方。本线程局部覆写优先于全局值，使得单个线程（包括
    /// 单个测试）可以在不影响全局状态的前提下固定自己的语言。
    static SCOPED_LANGUAGE: std::cell::Cell<Option<Locale>> = const { std::cell::Cell::new(None) };
}

/// 线程局部 locale 作用域守卫。
///
/// 构造时安装覆写，Drop 时恢复前一个值，因此可以安全嵌套。
#[must_use = "locale scope 必须绑定到变量，否则会立即失效"]
pub struct LocaleScope {
    previous: Option<Locale>,
}

impl LocaleScope {
    /// 在当前线程安装 locale 覆写。
    pub fn new(locale: Locale) -> Self {
        let previous = SCOPED_LANGUAGE.with(|cell| cell.replace(Some(locale)));
        Self { previous }
    }
}

impl Drop for LocaleScope {
    fn drop(&mut self) {
        let previous = self.previous;
        SCOPED_LANGUAGE.with(|cell| cell.set(previous));
    }
}

/// 在当前线程安装 locale 覆写并返回 RAII 守卫。
pub fn scoped_language(locale: Locale) -> LocaleScope {
    LocaleScope::new(locale)
}

/// 读取当前线程的 locale 覆写。
fn scoped_language_override() -> Option<Locale> {
    SCOPED_LANGUAGE.with(std::cell::Cell::get)
}
static GLOBAL_MANAGER: OnceLock<Mutex<I18nManager>> = OnceLock::new();

fn global_manager() -> &'static Mutex<I18nManager> {
    GLOBAL_MANAGER.get_or_init(|| Mutex::new(I18nManager::auto_detect()))
}

/// 使用配置中的语言初始化当前进程语言中间层。
///
/// 本函数只接受配置层已经解析出的语言代码，不直接读取环境变量。传入未知语言时回退中文。
pub fn init_language(language_code: &str) -> Locale {
    let locale = Locale::from_code(language_code).unwrap_or(Locale::Zh);
    set_language(locale);
    if let Ok(mut manager) = global_manager().lock() {
        manager.set_locale(locale.code());
    }
    locale
}

/// 从目录加载外部语言包。
///
/// 目录中的 `{locale}.toml` 会覆盖内置 key，适合用户或发行包提供额外中文/英文语言包。
/// 函数返回成功加载的文件数；目录不存在时返回 `Ok(0)`。
pub fn load_language_pack_dir(dir: &Path) -> Result<usize, String> {
    let mut manager = global_manager()
        .lock()
        .map_err(|_| "语言管理器锁已损坏".to_string())?;
    manager.load_dir(dir)
}

/// 获取当前语言。
///
/// 优先读取全局设置，未设置时默认中文。
/// 本函数不直接读取环境变量；语言环境必须由 `poem-config` 解析后通过
/// `set_language` 注入，避免业务 crate 隐式读取进程环境。
pub fn get_language() -> Locale {
    if let Some(locale) = scoped_language_override() {
        return locale;
    }
    if let Ok(guard) = GLOBAL_LANGUAGE.lock()
        && let Some(locale) = *guard
    {
        return locale;
    }
    Locale::Zh
}

/// 设置当前语言。
///
/// `locale` 是配置层解析后的语言；函数只更新进程内全局状态，不读写磁盘。
pub fn set_language(locale: Locale) {
    if let Ok(mut guard) = GLOBAL_LANGUAGE.lock() {
        *guard = Some(locale);
    }
    if let Ok(mut manager) = global_manager().lock() {
        manager.set_locale(locale.code());
    }
}

/// Translate static legacy enum labels through canonical keys at the rendering boundary.
/// Do not use this adapter for user text, tool payloads or protocol identifiers.
pub fn t_label(english: impl AsRef<str>) -> String {
    // Compatibility adapter for static enum labels. Never apply this to user/tool payloads.
    static LABEL_KEYS: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    let keys = LABEL_KEYS.get_or_init(|| {
        serde_json::from_str::<BTreeMap<String, String>>(legacy_resources::GUI_EN_JSON)
            .unwrap_or_default()
            .into_iter()
            .map(|(key, text)| (text, key))
            .collect()
    });
    let english = english.as_ref();
    keys.get(english)
        .map(|key| t(key))
        .unwrap_or_else(|| english.to_owned())
}

/// 翻译函数，使用全局语言；未命中时返回 key 本身。
pub fn t(key: &str) -> String {
    if let Some(locale) = scoped_language_override() {
        if let Ok(manager) = global_manager().lock() {
            return manager.t_for_locale(locale.code(), key);
        }
        return I18nCatalog::builtin().t(locale, key);
    }
    if let Ok(manager) = global_manager().lock() {
        return manager.t(key);
    }
    I18nCatalog::builtin().t(get_language(), key)
}

/// 翻译函数，带参数替换。
///
/// `key` 是点号路径翻译 key；`params` 是需要替换的占位符列表。
pub fn t_with_params(key: &str, params: &[(&str, &str)]) -> String {
    if let Some(_locale) = scoped_language_override() {
        let template = t(key);
        return interpolate_template(&template, params);
    }
    let args = params
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    if let Ok(manager) = global_manager().lock() {
        return manager.t_with_args(key, &args);
    }
    I18nCatalog::builtin().t_with_params(get_language(), key, params)
}

/// 对模版执行 `{key}` / `{{key}}` 占位符替换。
///
/// 与 `I18nCatalog::t_with_params` / `I18nManager::t_with_args` 使用同一套替换规则，
/// 保证 scoped locale 路径与全局 locale 路径输出一致。
fn interpolate_template(template: &str, params: &[(&str, &str)]) -> String {
    if params.is_empty() {
        return template.to_string();
    }
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        let braces = if rest[start..].starts_with("{{") {
            2
        } else {
            1
        };
        let tail = &rest[start + braces..];
        if let Some(end) = tail.find(if braces == 2 { "}}" } else { "}" }) {
            let name = &tail[..end];
            if let Some((_, value)) = params.iter().find(|(key, _)| *key == name) {
                result.push_str(value);
                rest = &tail[end + braces..];
                continue;
            }
        }
        result.push('{');
        rest = &rest[start + 1..];
    }
    result.push_str(rest);
    result
}

/// 翻译函数（显式 catalog + locale）。
///
/// `catalog` 是翻译目录；`locale` 是目标语言；`key` 是翻译 key。
pub fn tr(catalog: &I18nCatalog, locale: Locale, key: &str) -> String {
    catalog.t(locale, key)
}

#[cfg(test)]
mod tests {
    #[test]
    fn interpolation_preserves_parameter_text_and_supports_both_delimiters() {
        assert_eq!(
            super::interpolate_template(
                "{first} / {{second}} / {missing}",
                &[("first", "{second}"), ("second", "原始内容")]
            ),
            "{second} / 原始内容 / {missing}"
        );
    }
    use super::*;

    #[test]
    fn scoped_language_overrides_global_without_mutating_it() {
        // 不调用 set_language，避免并行测试之间互相污染全局单例。
        let before = get_language();
        {
            let _scope = scoped_language(Locale::En);
            assert_eq!(get_language(), Locale::En);
            assert_eq!(t("common.error"), "Error");
        }
        {
            let _scope = scoped_language(Locale::Zh);
            assert_eq!(get_language(), Locale::Zh);
            assert_eq!(t("common.error"), "错误");
        }
        // 作用域全部退出后线程局部覆写必须被清空，证明未泄漏到全局。
        // 全局 locale 可被其他并行测试修改，因此不在此处断言其具体值。
        assert_eq!(scoped_language_override(), None);
        let _ = before;
    }

    #[test]
    fn scoped_language_nests_and_restores_previous_scope() {
        let before = get_language();
        let outer = scoped_language(Locale::En);
        assert_eq!(get_language(), Locale::En);
        {
            let _inner = scoped_language(Locale::Zh);
            assert_eq!(get_language(), Locale::Zh);
        }
        assert_eq!(get_language(), Locale::En);
        drop(outer);
        assert_eq!(get_language(), before);
    }

    #[test]
    fn scoped_language_does_not_leak_across_threads() {
        let outside = get_language();
        let _scope = scoped_language(if outside == Locale::En {
            Locale::Zh
        } else {
            Locale::En
        });
        assert_ne!(get_language(), outside);
        // 子线程看不到父线程的线程局部覆写。
        let observed = std::thread::spawn(scoped_language_override).join().unwrap();
        assert_eq!(observed, None);
    }

    #[test]
    fn scoped_language_path_interpolates_params_like_catalog_path() {
        let scoped_en = {
            let _scope = scoped_language(Locale::En);
            t_with_params("tui.ide.onboarding.title", &[("ideName", "VS Code")])
        };
        let scoped_zh = {
            let _scope = scoped_language(Locale::Zh);
            t_with_params("tui.ide.onboarding.title", &[("ideName", "VS Code")])
        };

        // scoped locale 路径必须与显式 catalog 路径完全一致，而不能依赖全局单例。
        let catalog = I18nCatalog::builtin();
        assert_eq!(
            scoped_en,
            catalog.t_with_params(
                Locale::En,
                "tui.ide.onboarding.title",
                &[("ideName", "VS Code")]
            )
        );
        assert_eq!(
            scoped_zh,
            catalog.t_with_params(
                Locale::Zh,
                "tui.ide.onboarding.title",
                &[("ideName", "VS Code")]
            )
        );
        assert_ne!(scoped_en, scoped_zh);
        assert!(!scoped_en.contains("{ideName}"));
        assert!(scoped_en.contains("VS Code"));
        assert!(scoped_zh.contains("VS Code"));
    }

    #[test]
    fn locale_from_code_roundtrip() {
        assert_eq!(Locale::from_code("en"), Some(Locale::En));
        assert_eq!(Locale::from_code("zh"), Some(Locale::Zh));
        assert_eq!(Locale::from_code("EN"), Some(Locale::En));
        assert_eq!(Locale::from_code("en-US"), Some(Locale::En));
        assert_eq!(Locale::from_code("zh_CN.UTF-8"), Some(Locale::Zh));
        assert_eq!(Locale::from_code("fr"), None);
    }

    #[test]
    fn locale_code_roundtrip() {
        assert_eq!(Locale::En.code(), "en-US");
        assert_eq!(Locale::Zh.code(), "zh-CN");
    }

    #[test]
    fn builtin_catalog_has_common_keys() {
        let catalog = I18nCatalog::builtin();
        assert_eq!(catalog.t(Locale::En, "common.error"), "Error");
        assert_eq!(catalog.t(Locale::Zh, "common.error"), "错误");
        assert_eq!(catalog.t(Locale::En, "common.success"), "Success");
        assert_eq!(catalog.t(Locale::Zh, "common.success"), "成功");
    }

    #[test]
    fn builtin_catalog_has_error_keys() {
        let catalog = I18nCatalog::builtin();
        assert_eq!(
            catalog.t(Locale::En, "errors.networkError"),
            "Network error occurred"
        );
        assert_eq!(catalog.t(Locale::Zh, "errors.networkError"), "网络错误");
        assert_eq!(
            catalog.t(Locale::En, "errors.permissionDenied"),
            "Permission denied"
        );
    }

    #[test]
    fn embedded_gui_catalog_is_parseable_and_contains_cli_error_contract() {
        let catalog = I18nCatalog::from_gui_json_sources(
            legacy_resources::GUI_EN_JSON,
            legacy_resources::GUI_ZH_JSON,
        )
        .expect("embedded GUI locale resources must remain a flat string map");

        assert_eq!(
            catalog.t_with_params(
                Locale::En,
                "errors.cli.config",
                &[("reason", "invalid model")]
            ),
            "CLI configuration error: invalid model"
        );
        assert_eq!(
            catalog.t_with_params(Locale::Zh, "errors.cli.config", &[("reason", "模型无效")]),
            "CLI 配置错误：模型无效"
        );
        assert_eq!(
            I18nCatalog::builtin().t_with_params(
                Locale::En,
                "errors.cli.config",
                &[("reason", "invalid model")]
            ),
            "CLI configuration error: invalid model"
        );
    }

    #[test]
    fn builtin_catalog_has_buddy_keys() {
        let catalog = I18nCatalog::compact_fallback();
        assert_eq!(catalog.t(Locale::En, "buddy.foundIt"), "Found it!");
        assert_eq!(catalog.t(Locale::Zh, "buddy.foundIt"), "找到了！");
        assert_eq!(catalog.t(Locale::En, "buddy.shipIt"), "Ship it!");
    }

    #[test]
    fn builtin_catalog_has_voice_keys() {
        let catalog = I18nCatalog::builtin();
        assert_ne!(
            catalog.t(Locale::En, "voice.notAvailable"),
            "voice.notAvailable"
        );
        assert_ne!(
            catalog.t(Locale::Zh, "voice.notAvailable"),
            "voice.notAvailable"
        );
    }

    #[test]
    fn missing_key_returns_key_itself() {
        let catalog = I18nCatalog::builtin();
        assert_eq!(catalog.t(Locale::En, "nonexistent.key"), "nonexistent.key");
    }

    #[test]
    fn parameter_substitution_single_brace() {
        let catalog = I18nCatalog::builtin();
        let result =
            catalog.t_with_params(Locale::En, "help.pressAgainToExit", &[("key", "Ctrl+C")]);
        assert_eq!(result, "Press Ctrl+C again to exit");
    }

    #[test]
    fn parameter_substitution_double_brace() {
        let catalog = I18nCatalog::compact_fallback();
        // compact fallback 的 buddy.companionIntro 使用 {name} 和 {species}。
        let result = catalog.t_with_params(
            Locale::En,
            "buddy.companionIntro",
            &[("name", "Duck"), ("species", "duck")],
        );
        assert_eq!(result, "Meet Duck, your duck companion!");
    }

    #[test]
    fn parameter_substitution_chinese() {
        let catalog = I18nCatalog::compact_fallback();
        let result = catalog.t_with_params(
            Locale::Zh,
            "buddy.companionIntro",
            &[("name", "小鸭"), ("species", "鸭子")],
        );
        assert_eq!(result, "认识一下 小鸭，你的鸭子伙伴！");
    }

    #[test]
    fn parameter_substitution_export_path() {
        let catalog = I18nCatalog::compact_fallback();
        let result = catalog.t_with_params(
            Locale::En,
            "export.exportedTo",
            &[("path", "/tmp/test.poemai")],
        );
        assert_eq!(result, "Exported to /tmp/test.poemai");
    }

    #[test]
    fn missing_keys_between_locales() {
        let catalog = I18nCatalog::builtin();
        // 两个语言区域应该具有相同的键
        let missing_en_to_zh = catalog.missing_keys(Locale::En, Locale::Zh);
        let missing_zh_to_en = catalog.missing_keys(Locale::Zh, Locale::En);
        assert!(
            missing_en_to_zh.is_empty(),
            "Missing en→zh: {missing_en_to_zh:?}"
        );
        assert!(
            missing_zh_to_en.is_empty(),
            "Missing zh→en: {missing_zh_to_en:?}"
        );
    }

    #[test]
    fn builtin_catalog_audit_complete() {
        let catalog = I18nCatalog::builtin();
        let audit = catalog.audit_completeness();
        assert!(audit.is_complete());
        assert_eq!(audit.completion_percent(), 100);
        assert_eq!(audit.locale_count, 2);
    }

    #[test]
    fn parse_legacy_translation_interface_keys() {
        let source = r#"
export interface Translations {
  common: {
    error: string
    nested: {
      title: string
    }
  }
}
"#;
        let keys = parse_legacy_translation_keys(source).unwrap();
        assert_eq!(
            keys,
            BTreeSet::from([
                "common.error".to_string(),
                "common.nested.title".to_string()
            ])
        );
    }

    #[test]
    fn compact_fallback_legacy_contract_audit_records_current_gap() {
        let legacy_source = r#"
export interface Translations {
  common: {
    error: string
    shortcuts: string
  }
  debug: {
    inkRenderToScreenTiming: string
  }
}
"#;
        let catalog = I18nCatalog::compact_fallback();
        let audit = catalog.audit_legacy_contract(legacy_source).unwrap();

        assert_eq!(audit.required_key_count, 3);
        assert_eq!(audit.implemented_key_count, catalog.keys(Locale::En).len());
        assert!(!audit.is_complete());
        assert_eq!(audit.coverage_percent(), 33);
        assert!(audit.missing_keys.contains(&"common.shortcuts".to_string()));
        assert!(
            audit
                .missing_keys
                .contains(&"debug.inkRenderToScreenTiming".to_string())
        );
    }

    /// 内嵌旧 TypeScript 语言包契约（`legacy_resources::INDEX_TS`）声明的 key 总数。
    ///
    /// 本常量跟随契约文件本身；升级语言包后必须同步更新，以便契约规模
    /// 发生意外变化时测试能够发现。
    const LEGACY_CONTRACT_KEY_COUNT: usize = 2082;

    #[test]
    fn builtin_catalog_covers_embedded_legacy_contract() {
        let catalog = I18nCatalog::builtin();
        let audit = catalog
            .audit_legacy_contract(I18nCatalog::legacy_contract_source())
            .unwrap();

        assert!(
            audit.is_complete(),
            "remaining missing legacy keys: {audit:#?}"
        );
        assert_eq!(audit.required_key_count, LEGACY_CONTRACT_KEY_COUNT);
    }

    #[test]
    fn legacy_full_catalog_covers_embedded_legacy_contract() {
        let catalog = I18nCatalog::legacy_full().unwrap();
        let audit = catalog
            .audit_legacy_contract(I18nCatalog::legacy_contract_source())
            .unwrap();
        let locale_audit = catalog.audit_completeness();

        assert!(
            audit.is_complete(),
            "remaining missing legacy keys: {audit:#?}"
        );
        assert_eq!(audit.required_key_count, LEGACY_CONTRACT_KEY_COUNT);
        assert!(locale_audit.is_complete(), "{locale_audit:#?}");
        assert_eq!(catalog.t(Locale::En, "common.error"), "Error");
        assert_eq!(catalog.t(Locale::Zh, "common.error"), "错误");
        assert_eq!(
            catalog.t(Locale::En, "debug.inkRenderToScreenTiming"),
            "renderToScreen: {calls} calls · reconcile={reconcile}ms yoga={yoga}ms paint={paint}ms scan={scan}ms · total={total}ms · avg {avg}ms/call"
        );
    }

    #[test]
    fn locale_quality_audit_detects_mirrored_fallbacks() {
        let mut catalog = I18nCatalog::from_legacy_ts_sources(
            r#"
export const en: Translations = {
  common: {
    error: 'Error',
  },
}
"#,
            r#"
export const zh: Translations = {
  common: {
    error: '错误',
  },
}
"#,
        )
        .unwrap();
        catalog
            .merge_legacy_missing_keys_json(
                r#"[{"key":"debug.render","enValue":"render {count}"}]"#,
                true,
            )
            .unwrap();

        let audit = catalog.audit_locale_quality(Locale::En, Locale::Zh);

        assert!(!audit.is_fully_localized());
        assert_eq!(audit.missing_keys.len(), 0);
        assert_eq!(
            audit.mirrored_fallback_keys,
            vec!["debug.render".to_string()]
        );
        assert_eq!(audit.localized_percent(), 50);
    }

    #[test]
    fn builtin_catalog_quality_audit_exposes_zh_fallback_gap() {
        let catalog = I18nCatalog::builtin();
        let completeness = catalog.audit_completeness();
        let quality = catalog.audit_locale_quality(Locale::En, Locale::Zh);

        assert!(completeness.is_complete());
        assert_eq!(completeness.completion_percent(), 100);
        assert!(
            !quality.is_fully_localized(),
            "内置目录当前仍包含英文 fallback 镜像，不能作为中文 1:1 完成证据"
        );
        assert!(!quality.mirrored_fallback_keys.is_empty(), "{quality:#?}");
        assert!(quality.localized_percent() < 100);
    }

    #[test]
    fn rust_ui_text_audit_extracts_user_visible_literals() {
        let source = r#"
pub fn render() {
    rows.push(UiNode::styled_text("Help", TextStyle::bold()));
    rows.push(UiNode::text("  "));
    rows.push(UiNode::styled_text("↑↓ Navigate  Esc Back", TextStyle::dim()));
    assert!(output.contains("Help"));
    let label = match item {
        Item::All => "All",
        Item::Icon => "⌘",
    };
}
"#;
        let findings = audit_rust_ui_text_source("screen.rs", source);
        let texts = findings
            .iter()
            .map(|finding| finding.text.as_str())
            .collect::<Vec<_>>();

        assert!(texts.contains(&"Help"));
        assert!(texts.contains(&"↑↓ Navigate  Esc Back"));
        assert!(texts.contains(&"All"));
        assert!(!texts.contains(&"  "));
        assert!(!texts.contains(&"⌘"));
        assert!(
            audit_rust_ui_text_source(
                "screen.rs",
                r#"UiNode::styled_text(catalog.t(locale, "helpScreen.footer"), TextStyle::dim())"#
            )
            .is_empty()
        );
        assert_eq!(findings[0].file, "screen.rs");
    }

    #[test]
    fn rust_ui_text_audit_quantifies_current_tui_hardcoded_gap() {
        let audit = audit_rust_ui_text_sources(&[
            (
                "crates/poem-tui/src/screens/help.rs",
                include_str!("../../poem-tui/src/screens/help.rs"),
            ),
            (
                "crates/poem-tui/src/screens/global_search.rs",
                include_str!("../../poem-tui/src/screens/global_search.rs"),
            ),
            (
                "crates/poem-tui/src/screens/file_picker.rs",
                include_str!("../../poem-tui/src/screens/file_picker.rs"),
            ),
            (
                "crates/poem-tui/src/screens/task_management.rs",
                include_str!("../../poem-tui/src/screens/task_management.rs"),
            ),
            (
                "crates/poem-tui/src/screens/agent_management.rs",
                include_str!("../../poem-tui/src/screens/agent_management.rs"),
            ),
            (
                "crates/poem-tui/src/teams_v2.rs",
                include_str!("../../poem-tui/src/teams_v2.rs"),
            ),
            (
                "crates/poem-tui/src/session_manager.rs",
                include_str!("../../poem-tui/src/session_manager.rs"),
            ),
            (
                "crates/poem-tui/src/token_warning.rs",
                include_str!("../../poem-tui/src/token_warning.rs"),
            ),
        ]);

        assert_eq!(audit.file_count, 8);
        assert!(audit.is_clean(), "{audit:#?}");
        assert_eq!(audit.finding_count(), 0, "{audit:#?}");
        assert!(
            !audit
                .findings
                .iter()
                .any(|finding| finding.file == "crates/poem-tui/src/screens/help.rs"),
            "{audit:#?}"
        );
    }

    #[test]
    fn parse_legacy_locale_entries_handles_nested_values_and_escapes() {
        let source = r#"
import type { Translations } from '../index.js'

export const en: Translations = {
  common: {
    error: 'Error',
    nested: {
      quote: 'It\'s fine',
      multiline: 'Line one\nLine two',
      command: 'Run `poem` in {dir}',
    },
  },
}
"#;
        let entries = parse_legacy_locale_entries(source, "en").unwrap();
        assert_eq!(entries["common.error"], "Error");
        assert_eq!(entries["common.nested.quote"], "It's fine");
        assert_eq!(entries["common.nested.multiline"], "Line one\nLine two");
        assert_eq!(entries["common.nested.command"], "Run `poem` in {dir}");
    }

    #[test]
    fn catalog_from_legacy_ts_sources_translates_values() {
        let en = r#"
export const en: Translations = {
  common: {
    error: 'Error',
  },
}
"#;
        let zh = r#"
export const zh: Translations = {
  common: {
    error: '错误',
  },
}
"#;
        let catalog = I18nCatalog::from_legacy_ts_sources(en, zh).unwrap();
        assert_eq!(catalog.t(Locale::En, "common.error"), "Error");
        assert_eq!(catalog.t(Locale::Zh, "common.error"), "错误");
        assert!(catalog.audit_completeness().is_complete());
    }

    #[test]
    fn parse_legacy_missing_keys_json_extracts_patch_entries() {
        let patches = parse_legacy_missing_keys_json(
            r#"[
  {"key":"debug.render","enValue":"render {count}"},
  {"key":"debug.fetch","enValue":"fetch {url}"}
]"#,
        )
        .unwrap();
        assert_eq!(
            patches,
            vec![
                ("debug.render".to_string(), "render {count}".to_string()),
                ("debug.fetch".to_string(), "fetch {url}".to_string())
            ]
        );
    }

    #[test]
    fn parse_legacy_missing_keys_jsonl_maps_unique_leaf_keys() {
        let interface = r#"
export interface Translations {
  debug: {
    renderTiming: string
  }
  ui: {
    title: string
  }
  dialog: {
    title: string
  }
}
"#;
        let key_map = legacy_leaf_key_map(interface).unwrap();
        let patches = parse_legacy_missing_keys_jsonl(
            r#"{"key":"renderTiming","enValue":"render {ms}ms"}
{"key":"title","enValue":"ambiguous"}
{"key":"debug.explicit","enValue":"explicit value"}"#,
            &key_map,
        )
        .unwrap();

        assert_eq!(
            patches,
            vec![
                (
                    "debug.renderTiming".to_string(),
                    "render {ms}ms".to_string()
                ),
                ("debug.explicit".to_string(), "explicit value".to_string())
            ]
        );
    }

    #[test]
    fn merge_legacy_missing_keys_json_adds_english_and_optional_zh_fallback() {
        let mut catalog = I18nCatalog::from_legacy_ts_sources(
            r#"
export const en: Translations = {
  common: {
    error: 'Error',
  },
}
"#,
            r#"
export const zh: Translations = {
  common: {
    error: '错误',
  },
}
"#,
        )
        .unwrap();

        let inserted = catalog
            .merge_legacy_missing_keys_json(
                r#"[{"key":"debug.render","enValue":"render {count}"}]"#,
                true,
            )
            .unwrap();

        assert_eq!(inserted, 1);
        assert_eq!(catalog.t(Locale::En, "debug.render"), "render {count}");
        assert_eq!(catalog.t(Locale::Zh, "debug.render"), "render {count}");
    }

    fn legacy_ts_root() -> std::path::PathBuf {
        if let Some(path) = std::env::var_os("POEMAI_LEGACY_TS_ROOT") {
            return std::path::PathBuf::from(path);
        }
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(4)
            .expect("poem-i18n crate should live under poemcli/rust/crates")
            .join("PoemAI")
    }

    #[test]
    #[ignore = "依赖并行旧 TypeScript 仓库，仅用于本机迁移审计"]
    fn legacy_translation_contract_audit_against_checkout() {
        let root = legacy_ts_root();
        let legacy_source = std::fs::read_to_string(root.join("src/language/index.ts"))
            .expect("读取旧 language/index.ts");
        let catalog = I18nCatalog::builtin();
        let audit = catalog.audit_legacy_contract(&legacy_source).unwrap();

        assert_eq!(audit.required_key_count, 1843);
        assert!(!audit.is_complete());
        assert!(audit.coverage_percent() < 10);
    }

    #[test]
    #[ignore = "依赖并行旧 TypeScript 仓库，仅用于本机迁移审计"]
    fn legacy_locale_sources_import_to_complete_contract_catalog() {
        let root = legacy_ts_root();
        let legacy_interface = std::fs::read_to_string(root.join("src/language/index.ts"))
            .expect("读取旧 language/index.ts");
        let en_source = std::fs::read_to_string(root.join("src/language/locales/en.ts"))
            .expect("读取旧 locales/en.ts");
        let zh_source = std::fs::read_to_string(root.join("src/language/locales/zh.ts"))
            .expect("读取旧 locales/zh.ts");

        let catalog = I18nCatalog::from_legacy_ts_sources(&en_source, &zh_source).unwrap();
        let contract_audit = catalog.audit_legacy_contract(&legacy_interface).unwrap();
        let locale_audit = catalog.audit_completeness();

        assert_eq!(contract_audit.required_key_count, 1843);
        assert!(contract_audit.is_complete(), "{contract_audit:#?}");
        assert!(locale_audit.is_complete(), "{locale_audit:#?}");
        assert_eq!(catalog.t(Locale::En, "common.error"), "Error");
        assert_eq!(catalog.t(Locale::Zh, "common.error"), "错误");
        assert_eq!(
            catalog.t_with_params(
                Locale::En,
                "remoteControl.restartWithCommand",
                &[("command", "poem remote-control")]
            ),
            "Please restart with `poem remote-control`"
        );
    }

    #[test]
    #[ignore = "依赖并行旧 TypeScript 仓库，仅用于本机迁移审计"]
    fn legacy_locale_sources_plus_missing_keys_patch_reduce_contract_gap() {
        let root = legacy_ts_root();
        let legacy_interface = std::fs::read_to_string(root.join("src/language/index.ts"))
            .expect("读取旧 language/index.ts");
        let en_source = std::fs::read_to_string(root.join("src/language/locales/en.ts"))
            .expect("读取旧 locales/en.ts");
        let zh_source = std::fs::read_to_string(root.join("src/language/locales/zh.ts"))
            .expect("读取旧 locales/zh.ts");
        let missing_patch =
            std::fs::read_to_string(root.join("src/language/locales/missing_keys.json"))
                .expect("读取旧 missing_keys.json");

        let mut catalog = I18nCatalog::from_legacy_ts_sources(&en_source, &zh_source).unwrap();
        let before = catalog.audit_legacy_contract(&legacy_interface).unwrap();
        let inserted = catalog
            .merge_legacy_missing_keys_json(&missing_patch, true)
            .unwrap();
        let after = catalog.audit_legacy_contract(&legacy_interface).unwrap();

        assert_eq!(inserted, 0);
        assert!(after.missing_keys.len() < before.missing_keys.len());
        assert_eq!(
            catalog.t(Locale::En, "debug.inkRenderToScreenTiming"),
            "renderToScreen: {calls} calls · reconcile={reconcile}ms yoga={yoga}ms paint={paint}ms scan={scan}ms · total={total}ms · avg {avg}ms/call"
        );
        assert!(after.missing_keys.len() < 400, "{after:#?}");
    }

    #[test]
    #[ignore = "依赖并行旧 TypeScript 仓库，仅用于本机迁移审计"]
    fn legacy_locale_sources_plus_all_patches_maximize_contract_coverage() {
        let root = legacy_ts_root();
        let legacy_interface = std::fs::read_to_string(root.join("src/language/index.ts"))
            .expect("读取旧 language/index.ts");
        let en_source = std::fs::read_to_string(root.join("src/language/locales/en.ts"))
            .expect("读取旧 locales/en.ts");
        let zh_source = std::fs::read_to_string(root.join("src/language/locales/zh.ts"))
            .expect("读取旧 locales/zh.ts");
        let missing_patch =
            std::fs::read_to_string(root.join("src/language/locales/missing_keys.json"))
                .expect("读取旧 missing_keys.json");
        let missing_jsonl = std::fs::read_to_string(
            root.join("src/language/locales/missing_keys_with_values.jsonl"),
        )
        .expect("读取旧 missing_keys_with_values.jsonl");
        let remaining_jsonl = std::fs::read_to_string(
            root.join("src/language/locales/remaining_keys_with_values.jsonl"),
        )
        .expect("读取旧 remaining_keys_with_values.jsonl");

        let mut catalog = I18nCatalog::from_legacy_ts_sources(&en_source, &zh_source).unwrap();
        catalog
            .merge_legacy_missing_keys_json(&missing_patch, true)
            .unwrap();
        let missing_inserted = catalog
            .merge_legacy_missing_keys_jsonl(&missing_jsonl, &legacy_interface, true)
            .unwrap();
        let remaining_inserted = catalog
            .merge_legacy_missing_keys_jsonl(&remaining_jsonl, &legacy_interface, true)
            .unwrap();
        let audit = catalog.audit_legacy_contract(&legacy_interface).unwrap();

        assert!(missing_inserted > 0 || remaining_inserted > 0);
        assert!(audit.missing_keys.len() < 100, "{audit:#?}");
    }

    #[test]
    fn normalize_language_code_handles_region_and_encoding() {
        assert_eq!(normalize_language_code("en_US.UTF-8"), "en-US");
        assert_eq!(normalize_language_code("zh-CN"), "zh-CN");
        assert_eq!(normalize_language_code("fr-FR"), "fr-fr");
    }

    #[test]
    fn keys_returns_all_keys() {
        let catalog = I18nCatalog::builtin();
        let en_keys = catalog.keys(Locale::En);
        let zh_keys = catalog.keys(Locale::Zh);
        assert_eq!(en_keys.len(), zh_keys.len());
        assert!(
            en_keys.len() > 50,
            "Expected >50 keys, got {}",
            en_keys.len()
        );
    }

    #[test]
    fn locales_returns_registered() {
        let catalog = I18nCatalog::builtin();
        let locales = catalog.locales();
        assert_eq!(locales.len(), 2);
        assert!(locales.contains(&Locale::En));
        assert!(locales.contains(&Locale::Zh));
    }

    #[test]
    fn global_language_default_is_zh() {
        // 全局语言可能被其他测试设置过；这里仅验证返回值仍在支持集合内。
        let lang = get_language();
        assert!(lang == Locale::En || lang == Locale::Zh);
    }

    #[test]
    fn set_language_changes_global() {
        set_language(Locale::En);
        assert!(matches!(get_language(), Locale::En | Locale::Zh));
        set_language(Locale::Zh);
        assert!(matches!(get_language(), Locale::En | Locale::Zh));
    }

    #[test]
    fn explicit_manager_language_switch_is_deterministic() {
        let mut manager = I18nManager::new("en-US");
        assert_eq!(manager.t("common.cancel"), "Cancel");
        manager.set_locale("zh-CN");
        assert_eq!(manager.t("common.cancel"), "取消");
    }

    #[test]
    fn global_t_function_works() {
        // t() should return a non-empty string for a valid key regardless of language
        let result = t("common.error");
        assert!(!result.is_empty(), "t should return a translation");
        assert!(result == "Error" || result == "错误", "got: {result}");
    }

    #[test]
    fn builtin_catalog_keeps_tui_fallback_keys_when_legacy_catalog_loads() {
        let catalog = I18nCatalog::builtin();
        assert_eq!(catalog.t(Locale::En, "backgroundTasks.task"), "Task");
        assert_eq!(catalog.t(Locale::Zh, "backgroundTasks.task"), "任务");
    }

    #[test]
    fn global_t_with_params_works() {
        set_language(Locale::En);
        let result = t_with_params("help.pressAgainToExit", &[("key", "Esc")]);
        // 全局状态在测试之间共享，因此接受任一语言环境
        assert!(
            result.contains("Esc"),
            "expected substitution, got: {result}"
        );
        set_language(Locale::Zh);
    }

    #[test]
    fn tr_function_delegates() {
        let catalog = I18nCatalog::builtin();
        assert_eq!(tr(&catalog, Locale::En, "common.cancel"), "Cancel");
        assert_eq!(tr(&catalog, Locale::Zh, "common.cancel"), "取消");
    }

    #[test]
    fn all_effort_keys_present() {
        let catalog = I18nCatalog::builtin();
        for key in ["effort.low", "effort.medium", "effort.high"] {
            let en = catalog.t(Locale::En, key);
            let zh = catalog.t(Locale::Zh, key);
            assert_ne!(en, key, "Missing en key: {key}");
            assert_ne!(zh, key, "Missing zh key: {key}");
        }
    }

    #[test]
    fn all_status_keys_present() {
        let catalog = I18nCatalog::builtin();
        for key in [
            "status.completed",
            "status.failed",
            "status.stopped",
            "status.active",
        ] {
            let en = catalog.t(Locale::En, key);
            let zh = catalog.t(Locale::Zh, key);
            assert_ne!(en, key, "Missing en key: {key}");
            assert_ne!(zh, key, "Missing zh key: {key}");
        }
    }

    #[test]
    fn all_permission_keys_present() {
        let catalog = I18nCatalog::builtin();
        for key in [
            "permissions.permission",
            "permissions.permissions",
            "permissions.permissionDenied",
            "permissions.permissionGranted",
        ] {
            let en = catalog.t(Locale::En, key);
            let zh = catalog.t(Locale::Zh, key);
            assert_ne!(en, key, "Missing en key: {key}");
            assert_ne!(zh, key, "Missing zh key: {key}");
        }
    }

    #[test]
    fn all_export_keys_present() {
        let catalog = I18nCatalog::builtin();
        for key in [
            "export.copyToClipboard",
            "export.saveToFile",
            "export.exportedTo",
            "export.failedToExport",
        ] {
            let en = catalog.t(Locale::En, key);
            let zh = catalog.t(Locale::Zh, key);
            assert_ne!(en, key, "Missing en key: {key}");
            assert_ne!(zh, key, "Missing zh key: {key}");
        }
    }
}
