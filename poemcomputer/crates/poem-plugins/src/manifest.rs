use crate::PluginError;
use poem_i18n::{t, t_with_params};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::{io::Read, path::Path};

pub const MAX_PLUGIN_MANIFEST_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn validate_manifest_source_size(bytes: usize) -> Result<(), PluginError> {
    if bytes > MAX_PLUGIN_MANIFEST_BYTES {
        return Err(invalid("Plugin manifest exceeds 8 MiB"));
    }
    Ok(())
}

/// Bounded even when a live manifest grows after directory discovery.
pub fn read_manifest_text(path: impl AsRef<Path>) -> Result<String, PluginError> {
    let path = path.as_ref();
    let file = std::fs::File::open(path).map_err(|e| {
        invalid(format!(
            "Unable to read plugin manifest {}: {e}",
            path.display()
        ))
    })?;
    read_manifest_stream(file)
        .map_err(|error| invalid(format!("Plugin manifest {}: {error}", path.display())))
}

pub(crate) fn read_manifest_stream(reader: impl Read) -> Result<String, PluginError> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_PLUGIN_MANIFEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| invalid(format!("Unable to read plugin manifest: {e}")))?;
    validate_manifest_source_size(bytes.len())?;
    let mut text = String::from_utf8(bytes).map_err(|_| invalid("Plugin manifest is not UTF-8"))?;
    if text.starts_with('\u{feff}') {
        text.drain(..3);
    }
    Ok(text)
}

/// 插件作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PluginScope {
    /// 用户级插件。
    User,
    /// 项目级插件。
    Project,
    /// 本地插件。
    Local,
    /// 托管策略插件。
    Managed,
    /// 会话标志插件，不持久化。
    Flag,
}

impl PluginScope {
    /// 是否可写入 installed_plugins。
    pub fn is_persistable(&self) -> bool {
        !matches!(self, PluginScope::Flag)
    }

    /// 是否允许用户主动安装。
    pub fn is_installable(&self) -> bool {
        !matches!(self, PluginScope::Managed | PluginScope::Flag)
    }
}

/// 解析后的插件标识符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPluginIdentifier {
    /// 插件名称。
    pub name: String,
    /// 可选 marketplace 名称。
    pub marketplace: Option<String>,
}

/// 解析 `name` 或 `name@marketplace`。
pub fn parse_plugin_identifier(plugin: &str) -> ParsedPluginIdentifier {
    let mut parts = plugin.split('@');
    let name = parts.next().unwrap_or_default().trim().to_string();
    let marketplace = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    ParsedPluginIdentifier { name, marketplace }
}

/// 构造插件 ID。
pub fn build_plugin_id(name: &str, marketplace: Option<&str>) -> String {
    match marketplace.filter(|m| !m.trim().is_empty()) {
        Some(marketplace) => format!("{}@{}", name.trim(), marketplace.trim()),
        None => name.trim().to_string(),
    }
}

/// 判断 marketplace 是否为官方市场。
pub fn is_official_marketplace_name(marketplace: Option<&str>) -> bool {
    matches!(
        marketplace.map(|m| m.to_ascii_lowercase()),
        Some(name) if matches!(name.as_str(), "official" | "poem" | "poemai" | "poemai-official")
    )
}

/// 插件 manifest。
///
/// Manifest 描述插件 ID、版本、入口、依赖和权限声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    /// Execution model. Declarative packages never start an executable host.
    pub runtime: crate::package::PluginRuntime,
    /// Only software packages participate in application startup.
    pub software: bool,
    /// 插件 ID。
    pub id: String,
    /// 插件版本。
    pub version: String,
    /// 插件入口。
    pub entry: String,
    /// 权限声明。
    pub permissions: Vec<String>,
    /// WASM entry 暴露的动态工具声明。
    pub tools: Vec<crate::ToolDeclaration>,
    /// 插件描述。
    pub description: String,
    /// 多语言显示文案（`extensions.com.poem.i18n`）：语言标签 -> 名称/说明。空表示只有清单里的单语言文案。
    pub i18n: BTreeMap<String, LocalizedText>,
    /// 作者。
    pub author: String,
    /// 依赖列表（插件 ID -> 最低版本）。
    pub dependencies: BTreeMap<String, String>,
    /// Optional integrations. Missing/incompatible providers never block admission.
    pub optional_dependencies: BTreeMap<String, String>,
    /// Version of this plugin's public storage values; absent leaves legacy policy unchanged.
    pub storage_schema_version: Option<u32>,
    /// TS `dependencies` 数组归一化后的依赖引用。
    pub dependency_refs: Vec<String>,
    /// 最低宿主版本要求。
    pub min_host_version: Option<String>,
    /// Required host SDK/method contracts; distinct from capabilities provided by this plugin.
    pub required_capabilities: Vec<String>,
    /// 插件标签。
    pub tags: Vec<String>,
    /// 额外 slash command 定义。
    pub commands: ManifestCommands,
    /// 额外 agent 文件路径。
    pub agents: Vec<String>,
    /// 额外 skill 目录路径。
    pub skills: Vec<String>,
    /// 额外 output style 文件路径。
    pub output_styles: Vec<String>,
    /// manifest 内联或外部 hooks 声明。
    pub hooks: Option<Value>,
    /// manifest 内联或外部 MCP server 声明。
    pub mcp_servers: Option<Value>,
    /// manifest 内联或外部 LSP server 声明。
    pub lsp_servers: Option<Value>,
    /// 插件 settings 覆盖。
    pub settings: Option<Value>,
    /// 用户配置选项。
    pub user_config: BTreeMap<String, PluginUserConfigOption>,
    /// assistant-mode channel 声明。
    pub channels: Vec<PluginManifestChannel>,
    /// 插件对宿主提供的能力，例如 `mcp`、`skill`、`page`、`workflow`、`command`。
    pub capabilities: Vec<String>,
    /// 页面、导航和入口元数据；仅用于声明和展示，不在发现阶段执行。
    pub ui: Option<Value>,
    /// Optional package-relative image path or HTTPS image URL.
    pub icon: Option<String>,
}

/// Manifest 中的 command 定义。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ManifestCommands {
    /// 简单路径格式：`"./README.md"` 或数组。
    pub paths: Vec<String>,
    /// 对象映射格式：`{ "about": { "source": "./README.md" } }`。
    pub metadata: BTreeMap<String, CommandMetadata>,
}

/// TS `CommandMetadataSchema` 对应结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandMetadata {
    pub source: Option<String>,
    pub content: Option<String>,
    pub description: Option<String>,
    /// Localized command help text, selected using the active app language.
    pub description_i18n: BTreeMap<String, String>,
    pub argument_hint: Option<String>,
    /// Localized argument hint, selected using the active app language.
    pub argument_hint_i18n: BTreeMap<String, String>,
    pub model: Option<String>,
    pub allowed_tools: Vec<String>,
    /// Plugin-local MCP servers to connect on explicit user invocation only.
    pub activate_mcp: Vec<String>,
}

/// TS `PluginUserConfigOptionSchema` 对应结构。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginUserConfigOption {
    pub value_type: UserConfigValueType,
    pub title: String,
    pub description: String,
    pub required: bool,
    pub default: Option<Value>,
    pub multiple: bool,
    pub sensitive: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Eq for PluginUserConfigOption {}

/// 用户配置值类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserConfigValueType {
    String,
    Number,
    Boolean,
    Directory,
    File,
}

/// TS `PluginManifestChannel` 对应结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifestChannel {
    pub server: String,
    pub display_name: Option<String>,
    pub user_config: BTreeMap<String, PluginUserConfigOption>,
}

impl PluginManifest {
    /// 创建 manifest。
    ///
    /// `id`、`version`、`entry` 均不能为空。
    pub fn new(
        id: impl Into<String>,
        version: impl Into<String>,
        entry: impl Into<String>,
        permissions: Vec<String>,
    ) -> Result<Self, PluginError> {
        let manifest = Self {
            id: id.into(),
            version: version.into(),
            entry: entry.into(),
            runtime: crate::package::PluginRuntime::Legacy,
            software: false,
            permissions,
            tools: Vec::new(),
            description: String::new(),
            i18n: BTreeMap::new(),
            author: String::new(),
            dependencies: BTreeMap::new(),
            optional_dependencies: BTreeMap::new(),
            storage_schema_version: None,
            dependency_refs: Vec::new(),
            min_host_version: None,
            required_capabilities: Vec::new(),
            tags: Vec::new(),
            commands: ManifestCommands::default(),
            agents: Vec::new(),
            skills: Vec::new(),
            output_styles: Vec::new(),
            hooks: None,
            mcp_servers: None,
            lsp_servers: None,
            settings: None,
            user_config: BTreeMap::new(),
            channels: Vec::new(),
            capabilities: Vec::new(),
            ui: None,
            icon: None,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// 创建带完整信息的 manifest。
    pub fn with_details(
        id: impl Into<String>,
        version: impl Into<String>,
        entry: impl Into<String>,
        permissions: Vec<String>,
        description: impl Into<String>,
        author: impl Into<String>,
    ) -> Result<Self, PluginError> {
        let manifest = Self {
            id: id.into(),
            version: version.into(),
            entry: entry.into(),
            runtime: crate::package::PluginRuntime::Legacy,
            software: false,
            permissions,
            tools: Vec::new(),
            description: description.into(),
            i18n: BTreeMap::new(),
            author: author.into(),
            dependencies: BTreeMap::new(),
            optional_dependencies: BTreeMap::new(),
            storage_schema_version: None,
            dependency_refs: Vec::new(),
            min_host_version: None,
            required_capabilities: Vec::new(),
            tags: Vec::new(),
            commands: ManifestCommands::default(),
            agents: Vec::new(),
            skills: Vec::new(),
            output_styles: Vec::new(),
            hooks: None,
            mcp_servers: None,
            lsp_servers: None,
            settings: None,
            user_config: BTreeMap::new(),
            channels: Vec::new(),
            capabilities: Vec::new(),
            ui: None,
            icon: None,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// 设置依赖。
    pub fn with_dependencies(mut self, deps: BTreeMap<String, String>) -> Self {
        self.dependencies = deps;
        self
    }

    /// 设置标签。
    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    /// 设置最低宿主版本。
    pub fn with_min_host_version(mut self, version: impl Into<String>) -> Self {
        self.min_host_version = Some(version.into());
        self
    }

    /// 校验 manifest。
    ///
    /// 返回值表示 manifest 是否可安装。
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.id.trim().is_empty()
            || self.version.trim().is_empty()
            || (self.entry.trim().is_empty()
                && self.runtime != crate::package::PluginRuntime::Declarative)
        {
            return Err(PluginError::InvalidInput {
                reason: t("plugins.manifest.fieldsRequired"),
            });
        }
        if !is_valid_version(&self.version) {
            return Err(PluginError::InvalidInput {
                reason: t_with_params(
                    "plugins.manifest.invalidVersion",
                    &[("version", &self.version)],
                ),
            });
        }
        if let Some(minimum) = &self.min_host_version {
            parse_plugin_version(minimum)?;
        }
        if self
            .storage_schema_version
            .is_some_and(|version| version == 0 || version > 1_000_000)
        {
            return Err(invalid(
                "storageSchemaVersion must be an integer between 1 and 1000000",
            ));
        }
        crate::host_contract::validate_requirements(&self.required_capabilities)?;
        for requirement in self.dependencies.values() {
            dependency_version_matches("0.0.0", requirement)?;
        }
        for (id, requirement) in &self.optional_dependencies {
            validate_dependency_ref(id)?;
            dependency_version_matches("0.0.0", requirement)?;
            if self
                .dependencies
                .keys()
                .chain(&self.dependency_refs)
                .any(|required| {
                    crate::dependency_graph::matches_id(required, id)
                        || crate::dependency_graph::matches_id(id, required)
                })
            {
                return Err(invalid(format!(
                    "dependency {id} cannot be both required and optional"
                )));
            }
            if crate::dependency_graph::matches_id(&self.id, id) {
                return Err(invalid(format!(
                    "plugin {} cannot optionally depend on itself",
                    self.id
                )));
            }
        }
        validate_plugin_name(&self.id)?;
        let mut command_names = std::collections::BTreeSet::new();
        if self.commands.metadata.len() > crate::commands::MAX_PLUGIN_COMMANDS {
            return Err(invalid("Plugin command count exceeds 256"));
        }
        for name in self.commands.metadata.keys() {
            crate::commands::validate_plugin_command_name(name)?;
            crate::commands::validate_plugin_command_name(&format!("{}:{name}", self.id))?;
            if !command_names.insert(name.to_ascii_lowercase()) {
                return Err(invalid(format!(
                    "Duplicate plugin command name (case insensitive): {name}"
                )));
            }
        }
        let parsed = parse_plugin_identifier(&self.id);
        if parsed.name.is_empty()
            || parsed
                .name
                .chars()
                .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        {
            return Err(PluginError::InvalidInput {
                reason: t_with_params("plugins.manifest.invalidId", &[("id", &self.id)]),
            });
        }
        validate_tool_declarations(&self.tools)?;
        for capability in &self.capabilities {
            if capability.trim().is_empty()
                || capability.len() > 64
                || !capability
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(invalid(format!("invalid plugin capability: {capability}")));
            }
        }
        if let Some(ui) = &self.ui {
            validate_ui_declaration(ui)?;
        }
        if self.runtime == crate::package::PluginRuntime::Declarative && !self.tools.is_empty() {
            return Err(PluginError::InvalidInput {
                reason: "declarative plugins cannot declare executable tools".into(),
            });
        }
        if self.runtime == crate::package::PluginRuntime::Wasm
            && !self.entry.to_ascii_lowercase().ends_with(".wasm")
        {
            return Err(PluginError::InvalidInput {
                reason: "WASM runtime requires a .wasm entry".into(),
            });
        }
        if self.runtime == crate::package::PluginRuntime::Node
            && ![".js", ".mjs", ".cjs"]
                .iter()
                .any(|ext| self.entry.to_ascii_lowercase().ends_with(ext))
        {
            return Err(PluginError::InvalidInput {
                reason: "Node runtime requires a JavaScript entry".into(),
            });
        }
        if self.runtime.is_process() {
            crate::process_host::validate_entry(self.runtime, &self.entry)?;
            if !self.tools.is_empty() {
                return Err(crate::package::invalid(
                    "process tools must be discovered through MCP",
                ));
            }
        }
        Ok(())
    }
}

/// Host containers a plugin may put a component into. Adding a container means adding it here and
/// rendering `<PluginSlot name=…/>` in the host page.
pub const UI_SLOT_NAMES: &[&str] = &[
    "settings.api.sidebar.footer",
    "rail.products",
    "rail.footer",
    "sidebar.toolbar",
    "sidebar.footer",
    "input.toolbar",
    "message.actions",
    "settings.nav.footer",
];
const UI_SLOT_COMPONENTS: &[&str] = &["button"];
const UI_SLOT_ICONS: &[&str] = &[
    "download", "upload", "plus", "refresh", "settings", "plug", "search", "folder", "sparkles",
    "code", "palette", "flask", "message", "keyboard", "globe", "key",
];

/// `ui.slots`: `[{"slot","type","id","label","icon"?,"order"?,"action":{"type":"plugin-request"}}]`.
fn validate_ui_slots(
    slots: &Value,
    object: &serde_json::Map<String, Value>,
) -> Result<(), PluginError> {
    let slots = slots
        .as_array()
        .ok_or_else(|| invalid("plugin ui slots must be an array"))?;
    if slots.len() > 16 {
        return Err(invalid("plugin ui declares too many slots"));
    }
    let mut ids = std::collections::BTreeSet::new();
    for entry in slots {
        let entry = entry
            .as_object()
            .ok_or_else(|| invalid("plugin ui slot must be an object"))?;
        if entry.keys().any(|key| {
            !matches!(
                key.as_str(),
                "slot" | "type" | "id" | "label" | "icon" | "order" | "action"
            )
        }) {
            return Err(invalid("unknown plugin ui slot field"));
        }
        let slot = entry
            .get("slot")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !UI_SLOT_NAMES.contains(&slot) {
            return Err(invalid(format!("unknown plugin ui slot: {slot}")));
        }
        let kind = entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !UI_SLOT_COMPONENTS.contains(&kind) {
            return Err(invalid(format!(
                "unsupported plugin ui slot component: {kind}"
            )));
        }
        let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
        if id.is_empty()
            || id.len() > 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(invalid(
                "plugin ui slot id must be 1-32 letters, digits, - or _",
            ));
        }
        if !ids.insert(id.to_string()) {
            return Err(invalid("plugin ui slot id is duplicated"));
        }
        // label: plain string, or {locale: string} so it follows the app language.
        let label_ok = |text: &Value| {
            text.as_str().is_some_and(|t| {
                !t.trim().is_empty() && t.len() <= 80 && !t.chars().any(char::is_control)
            })
        };
        match entry.get("label") {
            Some(label) if label.is_object() => {
                let map = label.as_object().unwrap();
                if map.is_empty() || map.len() > 32 || !map.values().all(label_ok) {
                    return Err(invalid("plugin ui slot label is invalid"));
                }
            }
            Some(label) if label_ok(label) => {}
            _ => return Err(invalid("plugin ui slot requires a label")),
        }
        if entry
            .get("icon")
            .is_some_and(|v| v.as_str().is_none_or(|icon| !UI_SLOT_ICONS.contains(&icon)))
        {
            return Err(invalid("plugin ui slot icon is not supported"));
        }
        if entry
            .get("order")
            .is_some_and(|v| !v.as_i64().is_some_and(|n| (-1000..=1000).contains(&n)))
        {
            return Err(invalid(
                "plugin ui slot order must be an integer in -1000..=1000",
            ));
        }
        validate_slot_action(entry.get("action"), object)?;
    }
    Ok(())
}

/// `ui.chatModes`: which ways the plugin can take part in ordinary chat messages. The user picks
/// one in the plugin settings (`chatMode`); the default is off.
/// `observe`: after the built-in reply finishes the plugin is told and may append its own reply.
/// `takeover`: the plugin is asked first and may claim the message so the built-in model does not run.
pub const CHAT_MODES: &[&str] = &["observe", "takeover"];
fn validate_chat_modes(modes: &Value) -> Result<(), PluginError> {
    let modes = modes
        .as_array()
        .ok_or_else(|| invalid("plugin ui chatModes must be an array"))?;
    let mut seen = std::collections::BTreeSet::new();
    for mode in modes {
        let mode = mode.as_str().unwrap_or_default();
        if !CHAT_MODES.contains(&mode) || !seen.insert(mode) {
            return Err(invalid(
                "plugin ui chatModes must list observe and/or takeover once each",
            ));
        }
    }
    if modes.is_empty() {
        return Err(invalid("plugin ui chatModes must not be empty"));
    }
    Ok(())
}

/// `ui.commands`: `/` commands run by the plugin *process* (not expanded into a model prompt).
/// `[{"name","description","argumentHint"?}]`; the chat input shows them as `/<plugin>:<name>` and a
/// submit sends `slotRequest {id:"cmd:<name>", context:{sessionId,args}}` to the plugin.
fn validate_ui_commands(commands: &Value) -> Result<(), PluginError> {
    let commands = commands
        .as_array()
        .ok_or_else(|| invalid("plugin ui commands must be an array"))?;
    if commands.len() > 32 {
        return Err(invalid("plugin ui declares too many commands"));
    }
    let mut names = std::collections::BTreeSet::new();
    for entry in commands {
        let entry = entry
            .as_object()
            .ok_or_else(|| invalid("plugin ui command must be an object"))?;
        if entry
            .keys()
            .any(|key| !matches!(key.as_str(), "name" | "description" | "argumentHint"))
        {
            return Err(invalid("unknown plugin ui command field"));
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(invalid(
                "plugin ui command name must be 1-32 letters, digits, - or _",
            ));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(invalid("plugin ui command name is duplicated"));
        }
        let text_ok = |text: &Value, max: usize| {
            text.as_str().is_some_and(|t| {
                !t.trim().is_empty() && t.len() <= max && !t.chars().any(char::is_control)
            })
        };
        match entry.get("description") {
            Some(d) if d.is_object() => {
                let map = d.as_object().unwrap();
                if map.is_empty() || map.len() > 32 || !map.values().all(|v| text_ok(v, 200)) {
                    return Err(invalid("plugin ui command description is invalid"));
                }
            }
            Some(d) if text_ok(d, 200) => {}
            _ => return Err(invalid("plugin ui command requires a description")),
        }
        if entry.get("argumentHint").is_some_and(|v| !text_ok(v, 80)) {
            return Err(invalid("plugin ui command argumentHint is invalid"));
        }
    }
    Ok(())
}

/// `action`: `plugin-request` (wake the plugin process), `open-dialog` (the plugin's dialog page),
/// `open-page` (the plugin's page), `open-external` (a fixed http(s) `url`) or `open-settings` (a Settings tab, `tab` required).
fn validate_slot_action(
    action: Option<&Value>,
    ui: &serde_json::Map<String, Value>,
) -> Result<(), PluginError> {
    let action = action
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("plugin ui slot requires an action object"))?;
    let kind = action
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let allowed: &[&str] = match kind {
        "open-settings" => &["type", "tab"],
        "open-external" => &["type", "url"],
        _ => &["type"],
    };
    if action.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("unknown plugin ui slot action field"));
    }
    match kind {
        "plugin-request" => {}
        "open-dialog" => {
            if !ui.get("dialog").is_some_and(Value::is_object) {
                return Err(invalid("open-dialog action requires ui.dialog"));
            }
        }
        "open-page" => {
            let has_page = ui.get("route").is_some_and(Value::is_string)
                || ui
                    .get("entry")
                    .and_then(Value::as_str)
                    .is_some_and(|entry| !entry.trim().is_empty());
            if !has_page {
                return Err(invalid("open-page action requires ui.route or ui.entry"));
            }
        }
        "open-external" => {
            // The target is fixed in the manifest (never built from runtime data) and must be web.
            let url = action
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let ok = (url.starts_with("https://") || url.starts_with("http://"))
                && url.len() <= 2048
                && !url.chars().any(|c| c.is_control() || c.is_whitespace());
            if !ok {
                return Err(invalid("open-external action requires an http(s) url"));
            }
        }
        "open-settings" => {
            let tab = action
                .get("tab")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if tab.is_empty()
                || tab.len() > 32
                || !tab
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(invalid("open-settings action requires a valid tab"));
            }
        }
        _ => {
            return Err(invalid(format!(
                "unsupported plugin ui slot action: {kind}"
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_ui_declaration(ui: &Value) -> Result<(), PluginError> {
    let object = ui
        .as_object()
        .ok_or_else(|| invalid("plugin ui declaration must be an object"))?;
    if let Some(route) = object.get("route") {
        let route = route
            .as_str()
            .ok_or_else(|| invalid("plugin ui route must be a string"))?;
        if route.trim().is_empty() || route.len() > 128 || route.chars().any(|c| c.is_control()) {
            return Err(invalid("plugin ui route is invalid"));
        }
    } else if object
        .get("entry")
        .and_then(Value::as_str)
        .is_none_or(|entry| entry.trim().is_empty())
        && object.get("embed").is_none()
        && !["slots", "commands", "chatModes"].iter().any(|key| {
            object
                .get(*key)
                .is_some_and(|items| items.as_array().is_some_and(|items| !items.is_empty()))
        })
    {
        return Err(invalid(
            "plugin ui requires a route, built HTML entry, slots or commands",
        ));
    }
    if let Some(embed) = object.get("embed") {
        // A plugin-shipped native window shown inside the main window (Windows only).
        let exe = embed
            .as_object()
            .and_then(|embed| embed.get("exe"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if exe.trim().is_empty() || exe.len() > 256 || exe.chars().any(|c| c.is_control()) {
            return Err(invalid("plugin ui embed requires a package-relative exe"));
        }
    }
    if let Some(slots) = object.get("slots") {
        validate_ui_slots(slots, object)?;
    }
    if let Some(commands) = object.get("commands") {
        validate_ui_commands(commands)?;
    }
    if let Some(modes) = object.get("chatModes") {
        validate_chat_modes(modes)?;
    }
    for key in ["title", "icon", "navigation", "entry"] {
        if object.get(key).is_some_and(|value| !value.is_string()) {
            return Err(invalid(format!("plugin ui {key} must be a string")));
        }
    }
    // Optional placements. A settings tab appears in Settings; a dialog page is shown on demand
    // as a modal. Both load the same built HTML entry as the main page.
    if let Some(tab) = object.get("settingsTab") {
        let tab = tab
            .as_object()
            .ok_or_else(|| invalid("plugin ui settingsTab must be an object"))?;
        let id = tab.get("id").and_then(Value::as_str).unwrap_or_default();
        if id.is_empty()
            || id.len() > 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(invalid(
                "plugin ui settingsTab id must be 1-32 letters, digits, - or _",
            ));
        }
        if !matches!(
            tab.get("group").and_then(Value::as_str),
            Some("basics" | "ai" | "system")
        ) {
            return Err(invalid(
                "plugin ui settingsTab group must be basics, ai or system",
            ));
        }
        for key in ["title", "icon"] {
            if tab.get(key).is_some_and(|value| !value.is_string()) {
                return Err(invalid(format!(
                    "plugin ui settingsTab {key} must be a string"
                )));
            }
        }
        if tab
            .keys()
            .any(|key| !matches!(key.as_str(), "id" | "group" | "title" | "icon" | "keywords"))
        {
            return Err(invalid("unknown plugin ui settingsTab field"));
        }
        if tab.get("keywords").is_some_and(|value| {
            !value
                .as_array()
                .is_some_and(|items| items.len() <= 32 && items.iter().all(Value::is_string))
        }) {
            return Err(invalid(
                "plugin ui settingsTab keywords must be at most 32 strings",
            ));
        }
    }
    if let Some(dialog) = object.get("dialog") {
        let dialog = dialog
            .as_object()
            .ok_or_else(|| invalid("plugin ui dialog must be an object"))?;
        if dialog
            .keys()
            .any(|key| !matches!(key.as_str(), "title" | "marker"))
        {
            return Err(invalid("unknown plugin ui dialog field"));
        }
        // `marker` is a text the host looks for in tool results from this plugin's MCP server to
        // open the dialog; it must be a plain, bounded string.
        if dialog.get("marker").is_some_and(|value| {
            value.as_str().is_none_or(|marker| {
                marker.is_empty() || marker.len() > 128 || marker.chars().any(char::is_control)
            })
        }) {
            return Err(invalid("plugin ui dialog marker is invalid"));
        }
        if dialog.get("title").is_some_and(|value| !value.is_string()) {
            return Err(invalid("plugin ui dialog title must be a string"));
        }
    }
    if let Some(blocks) = object.get("blocks") {
        let blocks = blocks
            .as_array()
            .ok_or_else(|| invalid("plugin ui blocks must be an array"))?;
        if blocks.len() > 100 {
            return Err(invalid("plugin ui contains too many blocks"));
        }
        for block in blocks {
            let block = block
                .as_object()
                .ok_or_else(|| invalid("plugin ui block must be an object"))?;
            let kind = block
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("plugin ui block type is required"))?;
            if !matches!(kind, "heading" | "text" | "stat" | "link" | "action") {
                return Err(invalid(format!("unsupported plugin ui block type: {kind}")));
            }
            for key in ["text", "label", "value", "url", "action", "route"] {
                if block.get(key).is_some_and(|value| !value.is_string()) {
                    return Err(invalid(format!("plugin ui block {key} must be a string")));
                }
            }
            match kind {
                "heading" | "text" => {
                    if block.get("text").and_then(Value::as_str).is_none() {
                        return Err(invalid(format!("plugin ui {kind} block requires text")));
                    }
                }
                "stat" => {
                    if block.get("label").and_then(Value::as_str).is_none()
                        || block.get("value").and_then(Value::as_str).is_none()
                    {
                        return Err(invalid("plugin ui stat block requires label and value"));
                    }
                }
                "link" => {
                    let url = block.get("url").and_then(Value::as_str).unwrap_or_default();
                    if block.get("label").and_then(Value::as_str).is_none()
                        || !(url.starts_with("https://") || url.starts_with("http://"))
                    {
                        return Err(invalid("plugin ui link block requires an http(s) url"));
                    }
                }
                "action" => {
                    let action = block
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if block.get("label").and_then(Value::as_str).is_none()
                        || !matches!(action, "open-settings" | "refresh-catalog" | "open-route")
                    {
                        return Err(invalid("plugin ui action is not supported"));
                    }
                    if action == "open-route"
                        && block.get("route").and_then(Value::as_str).is_none()
                    {
                        return Err(invalid("plugin ui open-route action requires route"));
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    Ok(())
}

/// 插件在某一种语言下的显示文案；缺哪一项就回退到清单里的原文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalizedText {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// 把语言标签规范成小写、连字符分隔（`zh_CN` / `zh-cn` / `ZH-CN` 都变成 `zh-cn`）。
fn normalize_locale_tag(tag: &str) -> String {
    tag.trim().replace('_', "-").to_ascii_lowercase()
}

impl PluginManifest {
    /// 按应用语言挑选显示文案，返回 `(名称, 说明)`；名称缺省时为 `None`（调用方沿用插件 id 或原名）。
    ///
    /// 优先级：完全相同的语言标签 → 同语种（`zh-TW` 请求可用 `zh-CN`）→ 英文 → 清单原文。
    /// 单项缺失时只回退那一项，所以插件可以只翻译说明而不翻译名称。
    pub fn localized(&self, locale: &str) -> (Option<String>, String) {
        let wanted = normalize_locale_tag(locale);
        let language = wanted.split('-').next().unwrap_or("").to_string();
        let mut candidates: Vec<&LocalizedText> = Vec::new();
        let find = |pred: &dyn Fn(&str) -> bool| -> Option<&LocalizedText> {
            self.i18n
                .iter()
                .find(|(tag, _)| pred(&normalize_locale_tag(tag)))
                .map(|(_, text)| text)
        };
        if !wanted.is_empty() {
            candidates.extend(find(&|tag| tag == wanted));
            if !language.is_empty() {
                candidates.extend(find(&|tag| {
                    tag.split('-').next() == Some(language.as_str())
                }));
            }
        }
        candidates.extend(find(&|tag| tag.split('-').next() == Some("en")));
        let name = candidates
            .iter()
            .find_map(|text| text.name.clone().filter(|v| !v.trim().is_empty()));
        let description = candidates
            .iter()
            .find_map(|text| text.description.clone().filter(|v| !v.trim().is_empty()))
            .unwrap_or_else(|| self.description.clone());
        (name, description)
    }

    /// 从 manifest 文本解析插件。
    ///
    /// `source` 是插件 manifest 的 JSON 文本；返回值是结构化 manifest。
    ///
    /// 兼容旧 Rust fixture 的 `id`，也兼容旧 TS `PluginManifestSchema` 的
    /// `name` 字段。TS 侧 `version` 可选，Rust 内部仍需要稳定版本用于现有安装摘要，
    /// 因此缺失时使用 `0.0.0`。
    pub fn parse_manifest_text(source: &str) -> Result<Self, PluginError> {
        validate_manifest_source_size(source.len())?;
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let value: Value = serde_json::from_str(source).map_err(|e| PluginError::InvalidInput {
            reason: t_with_params(
                "plugins.manifestJsonParseFailed",
                &[("error", &e.to_string())],
            ),
        })?;
        let object = value.as_object().ok_or_else(|| PluginError::InvalidInput {
            reason: t("plugins.manifestMustBeJsonObject").to_string(),
        })?;

        if Self::uses_portable_manifest(object)? {
            return crate::package::parse_portable_manifest(object);
        }

        let id = string_field(object, "id")
            .or_else(|| string_field(object, "name"))
            .ok_or_else(|| PluginError::InvalidInput {
                reason: t("plugins.manifestMissingIdOrName").to_string(),
            })?;
        validate_plugin_name(&id)?;
        let version = string_field(object, "version").unwrap_or_else(|| "0.0.0".to_string());
        let entry = string_field(object, "entry").unwrap_or_else(|| "index.js".to_string());
        let permissions = string_array_field(object, "permissions")?;
        let description = string_field(object, "description").unwrap_or_default();
        let author = match object.get("author") {
            Some(Value::String(author)) => author.clone(),
            Some(Value::Object(author)) => string_field(author, "name").unwrap_or_default(),
            Some(_) => {
                return Err(PluginError::InvalidInput {
                    reason: t("plugins.authorMustBeStringOrNameObject").to_string(),
                });
            }
            None => String::new(),
        };
        let tags = string_array_field(object, "tags")
            .or_else(|_| string_array_field(object, "keywords"))?;
        let dependency_refs = dependency_refs_field(object, "dependencies")?;
        let mut manifest = Self::new(id, version, entry, permissions)?;
        manifest.description = description;
        manifest.i18n = parse_i18n_field(object.get("i18n"))?;
        manifest.author = author;
        manifest.tags = tags;
        manifest.dependency_refs = dependency_refs;
        manifest.optional_dependencies = match object.get("optionalDependencies") {
            None => BTreeMap::new(),
            Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                invalid(format!(
                    "optionalDependencies must map plugin identities to version ranges: {error}"
                ))
            })?,
        };
        manifest.storage_schema_version = object
            .get("storageSchemaVersion")
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| invalid("storageSchemaVersion must be a positive integer"))
            })
            .transpose()?;
        let camel_minimum = optional_string_field(object, "minHostVersion")?;
        let snake_minimum = optional_string_field(object, "min_host_version")?;
        if camel_minimum.is_some() && snake_minimum.is_some() && camel_minimum != snake_minimum {
            return Err(invalid("conflicting minimum host version fields"));
        }
        manifest.min_host_version = camel_minimum.or(snake_minimum);
        manifest.required_capabilities = string_array_field(object, "requiredCapabilities")?;
        if let Some(Value::Array(entries)) = object.get("dependencies") {
            for entry in entries {
                let id = normalize_dependency_ref(entry)?;
                let range = match entry {
                    Value::String(value) => {
                        value.split_once("@^").map(|(_, tail)| format!("^{tail}"))
                    }
                    Value::Object(value) => optional_string_field(value, "version")?,
                    _ => None,
                };
                if let Some(range) = range {
                    dependency_version_matches("0.0.0", &range)?;
                    if manifest
                        .dependencies
                        .insert(id.clone(), range.clone())
                        .is_some_and(|old| old != range)
                    {
                        return Err(invalid(format!("conflicting dependency ranges for {id}")));
                    }
                }
            }
        }
        manifest.tools = match object.get("tools") {
            None => Vec::new(),
            Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                PluginError::InvalidInput {
                    reason: t_with_params(
                        "plugins.manifestToolsFieldInvalid",
                        &[("error", &error.to_string())],
                    ),
                }
            })?,
        };
        manifest.commands = parse_commands_field(object.get("commands"))?;
        manifest.agents = parse_relative_path_list(object.get("agents"), ".md", "agents")?;
        manifest.skills = parse_relative_path_list(object.get("skills"), "", "skills")?;
        manifest.output_styles =
            parse_relative_path_list(object.get("outputStyles"), ".md", "outputStyles")?;
        manifest.hooks = parse_manifest_component_value(object.get("hooks"), "hooks")?;
        manifest.mcp_servers = parse_mcp_servers_field(object.get("mcpServers"))?;
        manifest.lsp_servers = parse_lsp_servers_field(object.get("lspServers"))?;
        manifest.settings = parse_optional_record(object.get("settings"), "settings")?;
        manifest.user_config = parse_user_config_map(object.get("userConfig"))?;
        manifest.channels = parse_channels(object.get("channels"))?;
        manifest.capabilities = string_array_field(object, "capabilities")?;
        manifest.ui = object.get("ui").cloned();
        manifest.icon = optional_string_field(object, "icon")?;
        manifest.software = match object.get("type").and_then(Value::as_str) {
            Some("software") => true,
            Some("mcp" | "skill" | "extension") => false,
            Some(_) => {
                return Err(invalid(
                    "plugin type must be software, mcp, skill or extension",
                ));
            }
            None if object.contains_key("type") => {
                return Err(invalid("plugin type must be a string"));
            }
            None => false,
        };
        if let Some(ui) = &manifest.ui {
            if !ui.is_object() {
                return Err(invalid("plugin ui declaration must be an object"));
            }
        }
        manifest.validate()?;
        Ok(manifest)
    }

    /// Never silently parse portable extension declarations as a legacy manifest.
    pub(crate) fn uses_portable_manifest(object: &Map<String, Value>) -> Result<bool, PluginError> {
        if object.contains_key("extensions") && !object.contains_key("$schema") {
            return Err(invalid(format!(
                "Plugin manifest declares extensions but is missing $schema; add \"$schema\": \"{}\" to the root plugin.json",
                crate::package::AGENT_PLUGIN_SCHEMA,
            )));
        }
        Ok(object.contains_key("$schema"))
    }

    /// 渲染安装摘要。
    ///
    /// 返回值用于 CLI、doctor 和验收记录，不包含外部路径内容。
    pub fn install_summary(&self) -> String {
        format!(
            "plugin={};version={};entry={};permissions={}",
            self.id,
            self.version,
            self.entry,
            self.permissions.len()
        )
    }

    /// 是否有指定权限。
    pub fn has_permission(&self, perm: &str) -> bool {
        self.permissions.iter().any(|p| p == perm)
    }

    /// 是否有指定标签。
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }

    /// 依赖数量。
    pub fn dependency_count(&self) -> usize {
        self.dependencies.len()
    }

    /// 用 marketplace entry 中的运行时组件声明补充已存在的 plugin.json manifest。
    ///
    /// 对齐 TS `pluginLoader.ts` 中 `hasManifest` 分支的合并语义：
    /// commands/agents/skills/outputStyles 追加到 manifest 声明，同名 command
    /// metadata 由 marketplace entry 覆盖；hooks 在两侧都是对象时做浅合并，
    /// marketplace entry 的同名键优先。
    pub fn supplement_from_marketplace_manifest(&mut self, marketplace_manifest: &PluginManifest) {
        self.commands
            .paths
            .extend(marketplace_manifest.commands.paths.iter().cloned());
        self.commands.metadata.extend(
            marketplace_manifest
                .commands
                .metadata
                .iter()
                .map(|(name, metadata)| (name.clone(), metadata.clone())),
        );
        self.agents
            .extend(marketplace_manifest.agents.iter().cloned());
        self.skills
            .extend(marketplace_manifest.skills.iter().cloned());
        self.output_styles
            .extend(marketplace_manifest.output_styles.iter().cloned());
        self.tools
            .extend(marketplace_manifest.tools.iter().cloned());
        self.hooks =
            merge_manifest_component_object(self.hooks.take(), marketplace_manifest.hooks.clone());
        for capability in &marketplace_manifest.capabilities {
            if !self.capabilities.contains(capability) {
                self.capabilities.push(capability.clone());
            }
        }
        if marketplace_manifest.icon.is_some() {
            self.icon = marketplace_manifest.icon.clone();
        }
        if marketplace_manifest.ui.is_some() {
            self.ui = marketplace_manifest.ui.clone();
        }
    }

    /// 按 marketplace entry 的 `strict` 语义补充已存在的 plugin.json manifest。
    ///
    /// TS loader 的业务规则是：当插件目录已有 plugin.json，marketplace entry
    /// 又声明 commands/agents/skills/hooks/outputStyles 时，只有 `strict: true`
    /// 才允许这些组件补充 plugin.json；非 strict 模式视为冲突并拒绝加载。
    pub fn supplement_from_marketplace_manifest_checked(
        &mut self,
        marketplace_manifest: &PluginManifest,
        strict: bool,
    ) -> Result<(), PluginError> {
        if !strict && marketplace_manifest.has_runtime_components() {
            return Err(invalid(format!(
                "Plugin {} has conflicting manifests: both plugin.json and marketplace entry specify components. Set strict: true in marketplace entry or remove component specs from one location.",
                self.id
            )));
        }
        self.supplement_from_marketplace_manifest(marketplace_manifest);
        Ok(())
    }

    /// 是否声明了会参与 TS marketplace/plugin.json 冲突判断的运行时组件。
    pub fn has_runtime_components(&self) -> bool {
        !self.commands.paths.is_empty()
            || !self.commands.metadata.is_empty()
            || !self.agents.is_empty()
            || !self.skills.is_empty()
            || !self.output_styles.is_empty()
            || !self.tools.is_empty()
            || self.hooks.is_some()
    }
}

fn validate_tool_declarations(tools: &[crate::ToolDeclaration]) -> Result<(), PluginError> {
    let mut tool_names = std::collections::BTreeSet::new();
    for tool in tools {
        if !is_valid_dynamic_tool_name(&tool.name) {
            return Err(invalid(format!(
                "plugin tool name is invalid: {}",
                tool.name
            )));
        }
        if tool.description.trim().is_empty() {
            return Err(invalid(format!(
                "plugin tool {} must include a description",
                tool.name
            )));
        }
        if !tool_names.insert(tool.name.to_ascii_lowercase()) {
            return Err(invalid(format!(
                "plugin tool name is duplicated: {}",
                tool.name
            )));
        }
        let mut parameter_names = std::collections::BTreeSet::new();
        for parameter in &tool.parameters {
            if !is_valid_dynamic_tool_name(&parameter.name) {
                return Err(invalid(format!(
                    "plugin tool {} parameter name is invalid: {}",
                    tool.name, parameter.name
                )));
            }
            if parameter.description.trim().is_empty() {
                return Err(invalid(format!(
                    "plugin tool {} parameter {} must include a description",
                    tool.name, parameter.name
                )));
            }
            if !matches!(
                parameter.param_type.as_str(),
                "string" | "number" | "integer" | "boolean" | "object" | "array"
            ) {
                return Err(invalid(format!(
                    "plugin tool {} parameter {} has unsupported type {}",
                    tool.name, parameter.name, parameter.param_type
                )));
            }
            if !parameter_names.insert(parameter.name.to_ascii_lowercase()) {
                return Err(invalid(format!(
                    "plugin tool {} parameter is duplicated: {}",
                    tool.name, parameter.name
                )));
            }
        }
    }
    Ok(())
}

fn is_valid_dynamic_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

/// 插件策略审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPolicyAudit {
    /// 是否允许安装/加载。
    pub allowed: bool,
    /// 命中的问题列表。
    pub issues: Vec<String>,
}

/// 执行插件策略审计。
pub fn audit_plugin_policy(
    manifest: &PluginManifest,
    host_version: &str,
    blocklist: &[String],
) -> PluginPolicyAudit {
    let mut issues = Vec::new();
    let id = manifest.id.to_ascii_lowercase();
    if blocklist.iter().any(|b| b.to_ascii_lowercase() == id) {
        issues.push(t_with_params(
            "plugins.manifest.onBlocklist",
            &[("id", &manifest.id)],
        ));
    }
    if let Some(min_host) = &manifest.min_host_version
        && compare_versions(host_version, min_host) == std::cmp::Ordering::Less
    {
        issues.push(format!(
            "宿主版本 {} 低于插件要求 {}",
            host_version, min_host
        ));
    }
    if manifest.permissions.iter().any(|permission| {
        matches!(permission.as_str(), "shell" | "network:all" | "fs:full")
            || permission.starts_with("fs.write:")
            || permission.starts_with("net.")
            || permission.starts_with("wasi.env:")
    }) && !manifest.has_tag("trusted")
    {
        issues.push(t("plugins.manifest.untrustedHighRisk"));
    }

    PluginPolicyAudit {
        allowed: issues.is_empty(),
        issues,
    }
}

/// Canonical SemVer, retaining legacy one/two-component numeric versions.
pub fn parse_plugin_version(value: &str) -> Result<semver::Version, PluginError> {
    if value.trim() != value || value.is_empty() {
        return Err(invalid("invalid plugin version"));
    }
    let suffix = value.find(['-', '+']).unwrap_or(value.len());
    let core = &value[..suffix];
    let parts: Vec<_> = core.split('.').collect();
    if parts.is_empty()
        || parts.len() > 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()))
    {
        return Err(invalid("invalid plugin version"));
    }
    let mut normalized = core.to_owned();
    for _ in parts.len()..3 {
        normalized.push_str(".0");
    }
    normalized.push_str(&value[suffix..]);
    semver::Version::parse(&normalized)
        .map_err(|error| invalid(format!("invalid plugin version {value}: {error}")))
}
pub(crate) fn is_valid_version(version: &str) -> bool {
    parse_plugin_version(version).is_ok()
}
/// Invalid legacy caller input has a deterministic order, never silently discards segments.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_plugin_version(a), parse_plugin_version(b)) {
        (Ok(a), Ok(b)) => a.cmp_precedence(&b),
        (Err(_), Ok(_)) => std::cmp::Ordering::Less,
        (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}
/// Plain numeric requirements retain the legacy minimum-version meaning.
pub fn dependency_version_matches(version: &str, requirement: &str) -> Result<bool, PluginError> {
    let version = parse_plugin_version(version)?;
    if let Ok(minimum) = parse_plugin_version(requirement) {
        return Ok(version.cmp_precedence(&minimum) != std::cmp::Ordering::Less);
    }
    let requirement = semver::VersionReq::parse(requirement)
        .map_err(|e| invalid(format!("invalid dependency range {requirement}: {e}")))?;
    Ok(requirement.matches(&version))
}
impl PluginManifest {
    pub fn validate_host_compatibility(&self, host_version: &str) -> Result<(), PluginError> {
        crate::host_contract::validate_requirements(&self.required_capabilities)?;
        for requirement in &self.required_capabilities {
            if !crate::host_contract::supports(requirement) {
                return Err(invalid(format!(
                    "Plugin {} requires unsupported host capability {requirement}",
                    self.id
                )));
            }
        }
        if let Some(minimum) = &self.min_host_version {
            let minimum = parse_plugin_version(minimum)?;
            let host = parse_plugin_version(host_version)?;
            if host.cmp_precedence(&minimum) == std::cmp::Ordering::Less {
                return Err(invalid(format!(
                    "Plugin {} requires host >= {}, current {}",
                    self.id, minimum, host
                )));
            }
        }
        Ok(())
    }
}

/// 校验插件名称，贴近 TS schema：非空且不能包含空格。
pub fn validate_plugin_name(name: &str) -> Result<(), PluginError> {
    if name.is_empty() {
        return Err(invalid("Plugin name cannot be empty"));
    }
    if name.contains(' ') {
        return Err(invalid(
            "Plugin name cannot contain spaces. Use kebab-case (e.g., \"my-plugin\")",
        ));
    }
    Ok(())
}

/// TS `PluginIdSchema`。
pub fn validate_plugin_id(id: &str) -> Result<(), PluginError> {
    let Some((plugin, marketplace)) = id.split_once('@') else {
        return Err(invalid("Plugin ID must be in format: plugin@marketplace"));
    };
    if plugin.is_empty() || marketplace.is_empty() || id.split('@').count() != 2 {
        return Err(invalid("Plugin ID must be in format: plugin@marketplace"));
    }
    if !valid_ident(plugin) || !valid_ident(marketplace) {
        return Err(invalid("Plugin ID must be in format: plugin@marketplace"));
    }
    Ok(())
}

const ALLOWED_OFFICIAL_MARKETPLACE_NAMES: &[&str] = &[
    "poem-code-marketplace",
    "poem-code-plugins",
    "poem-plugins-official",
    "poemai-marketplace",
    "poemai-plugins",
    "agent-skills",
    "life-sciences",
    "knowledge-work-plugins",
];

const NO_AUTO_UPDATE_OFFICIAL_MARKETPLACES: &[&str] = &["knowledge-work-plugins"];
const OFFICIAL_GITHUB_ORG: &str = "anthropics";

/// TS `isMarketplaceAutoUpdate`。
pub fn is_marketplace_auto_update(marketplace_name: &str, auto_update: Option<bool>) -> bool {
    auto_update.unwrap_or_else(|| {
        let name = marketplace_name.to_ascii_lowercase();
        ALLOWED_OFFICIAL_MARKETPLACE_NAMES.contains(&name.as_str())
            && !NO_AUTO_UPDATE_OFFICIAL_MARKETPLACES.contains(&name.as_str())
    })
}

/// TS `isBlockedOfficialName`。
pub fn is_blocked_official_name(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase();
    if ALLOWED_OFFICIAL_MARKETPLACE_NAMES.contains(&normalized.as_str()) {
        return false;
    }
    if !name.is_ascii() || starts_with_reserved_official_phrase(&normalized) {
        return true;
    }
    (normalized.contains("official")
        && (normalized.contains("poemai") || normalized.contains("poem")))
        || ((normalized.contains("poemai") || normalized.contains("poem"))
            && normalized.contains("official"))
}

/// TS `MarketplaceNameSchema`。
pub fn validate_marketplace_name(name: &str) -> Result<(), PluginError> {
    if name.is_empty() {
        return Err(invalid("Marketplace must have a name"));
    }
    if name.contains(' ') {
        return Err(invalid(
            "Marketplace name cannot contain spaces. Use kebab-case (e.g., \"my-marketplace\")",
        ));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") || name == "." {
        return Err(invalid(
            "Marketplace name cannot contain path separators (/ or \\), \"..\" sequences, or be \".\"",
        ));
    }
    if is_blocked_official_name(name) {
        return Err(invalid(
            "Marketplace name impersonates an official PoemAI/Poem marketplace",
        ));
    }
    match name.to_ascii_lowercase().as_str() {
        "inline" => Err(invalid(
            "Marketplace name \"inline\" is reserved for --plugin-dir session plugins",
        )),
        "builtin" => Err(invalid(
            "Marketplace name \"builtin\" is reserved for built-in plugins",
        )),
        _ => Ok(()),
    }
}

/// TS `validateOfficialNameSource` 的 Rust 迁移。
pub fn validate_official_name_source(
    name: &str,
    source_kind: &str,
    repo: Option<&str>,
    url: Option<&str>,
) -> Result<(), PluginError> {
    let normalized = name.to_ascii_lowercase();
    if !ALLOWED_OFFICIAL_MARKETPLACE_NAMES.contains(&normalized.as_str()) {
        return Ok(());
    }
    if source_kind == "github" {
        let repo = repo.unwrap_or_default().to_ascii_lowercase();
        if repo.starts_with(&format!("{OFFICIAL_GITHUB_ORG}/")) {
            return Ok(());
        }
        return Err(reserved_name_error(name));
    }
    if source_kind == "git" {
        let url = url.unwrap_or_default().to_ascii_lowercase();
        if url.contains("github.com/poemais/")
            || url.contains(&format!("git@github.com:{OFFICIAL_GITHUB_ORG}/"))
        {
            return Ok(());
        }
        return Err(reserved_name_error(name));
    }
    Err(invalid(format!(
        "The name '{name}' is reserved for official PoemAI marketplaces and can only be used with GitHub sources from the '{OFFICIAL_GITHUB_ORG}' organization."
    )))
}

/// TS `PluginSourceSchema` 验证。
pub fn validate_plugin_source(value: &Value) -> Result<(), PluginError> {
    match value {
        Value::String(path) => validate_relative_path(path, "plugin source"),
        Value::Object(object) => match string_field(object, "source").as_deref() {
            Some("npm") => {
                let package = required_string(object, "package", "npm source")?;
                if let Some(registry) = string_field(object, "registry") {
                    validate_url(&registry, "registry")?;
                }
                if package.is_empty() {
                    return Err(invalid("npm package cannot be empty"));
                }
                Ok(())
            }
            Some("pip") => {
                required_string(object, "package", "pip source")?;
                if let Some(registry) = string_field(object, "registry") {
                    validate_url(&registry, "registry")?;
                }
                Ok(())
            }
            Some("url") => {
                required_string(object, "url", "url source")?;
                validate_optional_git_sha(object)?;
                Ok(())
            }
            Some("github") => {
                let repo = required_string(object, "repo", "github source")?;
                validate_owner_repo(&repo)?;
                validate_optional_git_sha(object)?;
                Ok(())
            }
            Some("git-subdir") => {
                required_string(object, "url", "git-subdir source")?;
                let path = required_string(object, "path", "git-subdir source")?;
                if path.is_empty() {
                    return Err(invalid("git-subdir path cannot be empty"));
                }
                validate_optional_git_sha(object)?;
                Ok(())
            }
            Some(other) => Err(invalid(format!("unsupported plugin source: {other}"))),
            None => Err(invalid("plugin source object missing source discriminator")),
        },
        _ => Err(invalid("plugin source must be a relative path or object")),
    }
}

fn string_field(object: &Map<String, Value>, field: &str) -> Option<String> {
    object.get(field)?.as_str().map(ToOwned::to_owned)
}

fn required_string(
    object: &Map<String, Value>,
    field: &str,
    context: &str,
) -> Result<String, PluginError> {
    string_field(object, field).ok_or_else(|| invalid(format!("{context} missing {field}")))
}

fn string_array_field(
    object: &Map<String, Value>,
    field: &str,
) -> Result<Vec<String>, PluginError> {
    match object.get(field) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| invalid(format!("{field} must contain only strings")))
            })
            .collect(),
        Some(_) => Err(invalid(format!("{field} must be an array of strings"))),
    }
}

fn dependency_refs_field(
    object: &Map<String, Value>,
    field: &str,
) -> Result<Vec<String>, PluginError> {
    let Some(value) = object.get(field) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(invalid("dependencies must be an array"));
    };
    items.iter().map(normalize_dependency_ref).collect()
}

fn normalize_dependency_ref(value: &Value) -> Result<String, PluginError> {
    match value {
        Value::String(dep) => {
            let normalized = strip_version_suffix(dep);
            validate_dependency_ref(&normalized)?;
            Ok(normalized)
        }
        Value::Object(object) => {
            let name = required_string(object, "name", "dependency")?;
            if !valid_ident(&name) {
                return Err(invalid("Dependency object name has invalid format"));
            }
            if let Some(marketplace) = string_field(object, "marketplace") {
                if !valid_ident(&marketplace) {
                    return Err(invalid("Dependency object marketplace has invalid format"));
                }
                Ok(format!("{name}@{marketplace}"))
            } else {
                Ok(name)
            }
        }
        _ => Err(invalid("Dependency must be a string or object")),
    }
}

pub(crate) fn validate_dependency_ref(dep: &str) -> Result<(), PluginError> {
    let mut parts = dep.split('@');
    let name = parts.next().unwrap_or_default();
    if !valid_ident(name) {
        return Err(invalid(
            "Dependency must be a plugin name, optionally qualified with @marketplace",
        ));
    }
    if let Some(marketplace) = parts.next()
        && (!valid_ident(marketplace) || parts.next().is_some())
    {
        return Err(invalid(
            "Dependency must be a plugin name, optionally qualified with @marketplace",
        ));
    }
    Ok(())
}

fn strip_version_suffix(dep: &str) -> String {
    dep.split_once("@^")
        .map(|(base, _)| base.to_string())
        .unwrap_or_else(|| dep.to_string())
}

/// 解析 `i18n`：`{ "zh-CN": { "name": "…", "description": "…" }, "en": {…} }`。
/// 语言标签只允许字母、数字、`-`、`_`（最长 35）；每种语言只认 name 和 description，别的键直接拒绝，避免拼写错误被静默忽略。
pub(crate) fn parse_i18n_field(
    value: Option<&Value>,
) -> Result<BTreeMap<String, LocalizedText>, PluginError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let Value::Object(map) = value else {
        return Err(invalid("i18n must be an object keyed by language tag"));
    };
    if map.len() > 64 {
        return Err(invalid("i18n supports at most 64 languages"));
    }
    let mut out = BTreeMap::new();
    for (tag, entry) in map {
        if tag.is_empty()
            || tag.len() > 35
            || !tag
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err(invalid(format!("i18n language tag is invalid: {tag}")));
        }
        let Value::Object(fields) = entry else {
            return Err(invalid(format!("i18n.{tag} must be an object")));
        };
        reject_unknown_keys(fields, &["name", "description"], "i18n entry")?;
        let text = |key: &str| -> Result<Option<String>, PluginError> {
            match fields.get(key) {
                None => Ok(None),
                Some(Value::String(v)) if v.chars().count() <= 512 => {
                    Ok(Some(v.trim().to_string()))
                }
                Some(Value::String(_)) => Err(invalid(format!(
                    "i18n.{tag}.{key} is longer than 512 characters"
                ))),
                Some(_) => Err(invalid(format!("i18n.{tag}.{key} must be a string"))),
            }
        };
        let key = normalize_locale_tag(tag);
        if out
            .keys()
            .any(|existing: &String| normalize_locale_tag(existing) == key)
        {
            return Err(invalid(format!("i18n language tag is duplicated: {tag}")));
        }
        out.insert(
            tag.clone(),
            LocalizedText {
                name: text("name")?,
                description: text("description")?,
            },
        );
    }
    Ok(out)
}

fn parse_commands_field(value: Option<&Value>) -> Result<ManifestCommands, PluginError> {
    let Some(value) = value else {
        return Ok(ManifestCommands::default());
    };
    match value {
        Value::String(path) => {
            validate_relative_path(path, "commands")?;
            Ok(ManifestCommands {
                paths: vec![path.clone()],
                metadata: BTreeMap::new(),
            })
        }
        Value::Array(items) => {
            let mut paths = Vec::new();
            for item in items {
                let path = item
                    .as_str()
                    .ok_or_else(|| invalid("commands array must contain paths"))?;
                validate_relative_path(path, "commands")?;
                paths.push(path.to_string());
            }
            Ok(ManifestCommands {
                paths,
                metadata: BTreeMap::new(),
            })
        }
        Value::Object(object) => {
            let mut metadata = BTreeMap::new();
            for (name, entry) in object {
                let Value::Object(entry) = entry else {
                    return Err(invalid("command metadata must be objects"));
                };
                metadata.insert(name.clone(), parse_command_metadata(entry)?);
            }
            Ok(ManifestCommands {
                paths: Vec::new(),
                metadata,
            })
        }
        _ => Err(invalid("commands must be a path, array, or object mapping")),
    }
}

fn parse_command_metadata(object: &Map<String, Value>) -> Result<CommandMetadata, PluginError> {
    let source = optional_string_field(object, "source")?;
    let content = optional_string_field(object, "content")?;
    match (source.is_some(), content.is_some()) {
        (true, false) | (false, true) => {}
        _ => {
            return Err(invalid(
                "Command must have either \"source\" (file path) or \"content\" (inline markdown), but not both",
            ));
        }
    }
    if let Some(path) = &source {
        validate_relative_path(path, "command source")?;
    }
    let activate_mcp = string_array_field(object, "activateMcp")?;
    if activate_mcp.len() > 16 {
        return Err(invalid(
            "Command activateMcp allows at most 16 local servers",
        ));
    }
    let mut names = std::collections::HashSet::new();
    for name in &activate_mcp {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"_.-".contains(&ch))
            || !names.insert(name.to_ascii_lowercase())
        {
            return Err(invalid(
                "Command activateMcp requires unique plugin-local server names (ASCII letters, digits, _, - or .)",
            ));
        }
    }
    let (description, description_i18n) = localized_command_field(object, "description", 200)?;
    let (argument_hint, argument_hint_i18n) = localized_command_field(object, "argumentHint", 80)?;
    Ok(CommandMetadata {
        source,
        content,
        description,
        description_i18n,
        argument_hint,
        argument_hint_i18n,
        model: optional_string_field(object, "model")?,
        allowed_tools: string_array_field(object, "allowedTools")?,
        activate_mcp,
    })
}

fn localized_command_field(
    object: &Map<String, Value>,
    field: &str,
    max_bytes: usize,
) -> Result<(Option<String>, BTreeMap<String, String>), PluginError> {
    let Some(value) = object.get(field) else {
        return Ok((None, BTreeMap::new()));
    };
    let valid_text = |text: &str| {
        !text.trim().is_empty() && text.len() <= max_bytes && !text.chars().any(char::is_control)
    };
    match value {
        Value::String(text) if text.len() <= max_bytes && !text.chars().any(char::is_control) => {
            Ok((Some(text.clone()), BTreeMap::new()))
        }
        Value::String(_) => Err(invalid(format!("{field} is invalid"))),
        Value::Object(entries) if !entries.is_empty() && entries.len() <= 32 => {
            let mut translations = BTreeMap::<String, String>::new();
            for (locale, value) in entries {
                if locale.is_empty()
                    || locale.len() > 35
                    || !locale
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Err(invalid(format!("{field} language tag is invalid")));
                }
                let Some(text) = value.as_str().filter(|text| valid_text(text)) else {
                    return Err(invalid(format!("{field} translation is invalid")));
                };
                let normalized = normalize_locale_tag(locale);
                if translations
                    .keys()
                    .any(|existing| normalize_locale_tag(existing) == normalized)
                {
                    return Err(invalid(format!("{field} language tag is duplicated")));
                }
                translations.insert(locale.clone(), text.to_string());
            }
            Ok((None, translations))
        }
        Value::Object(_) => Err(invalid(format!("{field} translations are invalid"))),
        _ => Err(invalid(format!(
            "{field} must be a string or localized text map"
        ))),
    }
}

fn parse_relative_path_list(
    value: Option<&Value>,
    required_suffix: &str,
    field: &str,
) -> Result<Vec<String>, PluginError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values: Vec<&str> = match value {
        Value::String(path) => vec![path.as_str()],
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .ok_or_else(|| invalid(format!("{field} array must contain only strings")))
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(invalid(format!("{field} must be a path or array of paths"))),
    };
    let mut paths = Vec::new();
    for path in values {
        validate_relative_path(path, field)?;
        if !required_suffix.is_empty() && !path.ends_with(required_suffix) {
            return Err(invalid(format!(
                "{field} path must end with {required_suffix}"
            )));
        }
        paths.push(path.to_string());
    }
    Ok(paths)
}

fn parse_manifest_component_value(
    value: Option<&Value>,
    field: &str,
) -> Result<Option<Value>, PluginError> {
    let Some(value) = value else {
        return Ok(None);
    };
    validate_path_or_record_or_array(value, field, false)?;
    Ok(Some(value.clone()))
}

fn merge_manifest_component_object(
    base: Option<Value>,
    supplement: Option<Value>,
) -> Option<Value> {
    match (base, supplement) {
        (None, None) => None,
        (Some(base), None) => Some(base),
        (None, Some(supplement)) => Some(supplement),
        (Some(Value::Object(mut base)), Some(Value::Object(supplement))) => {
            base.extend(supplement);
            Some(Value::Object(base))
        }
        (_, Some(supplement)) => Some(supplement),
    }
}

fn parse_mcp_servers_field(value: Option<&Value>) -> Result<Option<Value>, PluginError> {
    let Some(value) = value else {
        return Ok(None);
    };
    validate_path_or_record_or_array(value, "mcpServers", true)?;
    Ok(Some(value.clone()))
}

fn parse_lsp_servers_field(value: Option<&Value>) -> Result<Option<Value>, PluginError> {
    let Some(value) = value else {
        return Ok(None);
    };
    validate_path_or_record_or_array(value, "lspServers", false)?;
    Ok(Some(value.clone()))
}

fn validate_path_or_record_or_array(
    value: &Value,
    field: &str,
    allow_mcpb: bool,
) -> Result<(), PluginError> {
    match value {
        Value::String(path) => {
            if allow_mcpb && is_mcpb_path(path) {
                Ok(())
            } else {
                validate_relative_json_path(path, field)
            }
        }
        Value::Object(_) => Ok(()),
        Value::Array(items) => {
            for item in items {
                validate_path_or_record_or_array(item, field, allow_mcpb)?;
            }
            Ok(())
        }
        _ => Err(invalid(format!("{field} must be a path, object, or array"))),
    }
}

fn parse_optional_record(value: Option<&Value>, field: &str) -> Result<Option<Value>, PluginError> {
    match value {
        None => Ok(None),
        Some(Value::Object(_)) => Ok(value.cloned()),
        Some(_) => Err(invalid(format!("{field} must be an object"))),
    }
}

fn parse_user_config_map(
    value: Option<&Value>,
) -> Result<BTreeMap<String, PluginUserConfigOption>, PluginError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let Value::Object(object) = value else {
        return Err(invalid("userConfig must be an object"));
    };
    let mut options = BTreeMap::new();
    for (key, value) in object {
        validate_user_config_key(key)?;
        let Value::Object(option) = value else {
            return Err(invalid("userConfig options must be objects"));
        };
        options.insert(key.clone(), parse_user_config_option(option)?);
    }
    Ok(options)
}

fn parse_user_config_option(
    object: &Map<String, Value>,
) -> Result<PluginUserConfigOption, PluginError> {
    let known = [
        "type",
        "title",
        "description",
        "required",
        "default",
        "multiple",
        "sensitive",
        "min",
        "max",
    ];
    reject_unknown_keys(object, &known, "userConfig option")?;
    let value_type = match required_string(object, "type", "userConfig option")?.as_str() {
        "string" => UserConfigValueType::String,
        "number" => UserConfigValueType::Number,
        "boolean" => UserConfigValueType::Boolean,
        "directory" => UserConfigValueType::Directory,
        "file" => UserConfigValueType::File,
        other => return Err(invalid(format!("unsupported userConfig type: {other}"))),
    };
    let default = object.get("default").cloned();
    if let Some(default) = &default {
        validate_user_config_default(default)?;
    }
    Ok(PluginUserConfigOption {
        value_type,
        title: required_string(object, "title", "userConfig option")?,
        description: required_string(object, "description", "userConfig option")?,
        required: bool_field(object, "required")?.unwrap_or(false),
        default,
        multiple: bool_field(object, "multiple")?.unwrap_or(false),
        sensitive: bool_field(object, "sensitive")?.unwrap_or(false),
        min: number_field(object, "min")?,
        max: number_field(object, "max")?,
    })
}

fn parse_channels(value: Option<&Value>) -> Result<Vec<PluginManifestChannel>, PluginError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(invalid("channels must be an array"));
    };
    let mut channels = Vec::new();
    for item in items {
        let Value::Object(object) = item else {
            return Err(invalid("channel entries must be objects"));
        };
        reject_unknown_keys(object, &["server", "displayName", "userConfig"], "channel")?;
        let server = required_string(object, "server", "channel")?;
        if server.is_empty() {
            return Err(invalid("channel server cannot be empty"));
        }
        channels.push(PluginManifestChannel {
            server,
            display_name: optional_string_field(object, "displayName")?,
            user_config: parse_user_config_map(object.get("userConfig"))?,
        });
    }
    Ok(channels)
}

fn optional_string_field(
    object: &Map<String, Value>,
    field: &str,
) -> Result<Option<String>, PluginError> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(invalid(format!("{field} must be a string"))),
    }
}

fn bool_field(object: &Map<String, Value>, field: &str) -> Result<Option<bool>, PluginError> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid(format!("{field} must be a boolean"))),
    }
}

fn number_field(object: &Map<String, Value>, field: &str) -> Result<Option<f64>, PluginError> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::Number(value)) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| invalid(format!("{field} must be a finite number"))),
        Some(_) => Err(invalid(format!("{field} must be a number"))),
    }
}

fn validate_relative_json_path(path: &str, context: &str) -> Result<(), PluginError> {
    validate_relative_path(path, context)?;
    if !path.ends_with(".json") {
        return Err(invalid(format!("{context} path must end with .json")));
    }
    Ok(())
}

fn validate_relative_path(path: &str, context: &str) -> Result<(), PluginError> {
    if !path.starts_with("./") {
        return Err(invalid(format!("{context} path must start with ./")));
    }
    if path
        .split(['/', '\\'])
        .any(|component| matches!(component, ".." | ""))
    {
        return Err(invalid(format!(
            "{context} path cannot contain path traversal or empty path segments"
        )));
    }
    Ok(())
}

fn is_mcpb_path(path: &str) -> bool {
    (path.starts_with("./") || path.starts_with("http://") || path.starts_with("https://"))
        && (path.ends_with(".mcpb") || path.ends_with(".dxt"))
}

fn validate_url(url: &str, context: &str) -> Result<(), PluginError> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(())
    } else {
        Err(invalid(format!("{context} must be a URL")))
    }
}

fn validate_optional_git_sha(object: &Map<String, Value>) -> Result<(), PluginError> {
    if let Some(sha) = optional_string_field(object, "sha")?
        && (sha.len() != 40
            || !sha
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
    {
        return Err(invalid(
            "Must be a full 40-character lowercase git commit SHA",
        ));
    }
    Ok(())
}

fn validate_owner_repo(repo: &str) -> Result<(), PluginError> {
    let parts: Vec<&str> = repo.split('/').collect();
    if parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty() {
        Ok(())
    } else {
        Err(invalid("GitHub repository must be in owner/repo format"))
    }
}

fn validate_user_config_key(key: &str) -> Result<(), PluginError> {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return Err(invalid("Option keys must be valid identifiers"));
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(invalid(
            "Option keys must be valid identifiers (letters, digits, underscore; no leading digit)",
        ));
    }
    Ok(())
}

fn validate_user_config_default(value: &Value) -> Result<(), PluginError> {
    match value {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(()),
        Value::Array(items) if items.iter().all(Value::is_string) => Ok(()),
        _ => Err(invalid(
            "userConfig default must be string, number, boolean, or array of strings",
        )),
    }
}

fn reject_unknown_keys(
    object: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
) -> Result<(), PluginError> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(format!("{context} contains unknown key: {key}")));
        }
    }
    Ok(())
}

fn valid_ident(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn starts_with_reserved_official_phrase(name: &str) -> bool {
    for prefix in ["poemai", "poem"] {
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        let rest = rest.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        if rest.starts_with("marketplace")
            || rest.starts_with("plugins")
            || rest.starts_with("official")
        {
            return true;
        }
    }
    false
}

fn reserved_name_error(name: &str) -> PluginError {
    invalid(format!(
        "The name '{name}' is reserved for official PoemAI marketplaces. Only repositories from 'github.com/{OFFICIAL_GITHUB_ORG}/' can use this name."
    ))
}

fn invalid(reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 manifest 文本解析。
    #[test]
    fn package_icon_metadata_parses_and_merges() {
        let mut manifest =
            PluginManifest::parse_manifest_text(r#"{"name":"demo","icon":"assets/icon.png"}"#)
                .unwrap();
        assert_eq!(manifest.icon.as_deref(), Some("assets/icon.png"));
        assert!(PluginManifest::parse_manifest_text(r#"{"name":"demo","icon":42}"#).is_err());
        let other = PluginManifest::parse_manifest_text(
            r#"{"name":"demo","icon":"https://example.com/icon.svg"}"#,
        )
        .unwrap();
        manifest.supplement_from_marketplace_manifest(&other);
        assert_eq!(manifest.icon, other.icon);
    }

    #[test]
    fn manifest_text_is_parsed() {
        let manifest = PluginManifest::parse_manifest_text(
            r#"{"id":"core","version":"1.0.0","entry":"index.js","permissions":["fs","net"]}"#,
        )
        .unwrap();
        assert_eq!(
            manifest.install_summary(),
            "plugin=core;version=1.0.0;entry=index.js;permissions=2"
        );
    }

    #[test]
    fn manifest_dynamic_tools_are_strictly_parsed_and_validated() {
        let manifest = PluginManifest::parse_manifest_text(
            r#"{
                "id":"wasm-tools",
                "version":"1.0.0",
                "entry":"plugin.wasm",
                "tools":[{
                    "name":"transform",
                    "description":"Transform input",
                    "parameters":[{
                        "name":"input",
                        "description":"Input value",
                        "paramType":"string",
                        "required":true
                    }]
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(manifest.tools.len(), 1);
        assert_eq!(manifest.tools[0].parameters[0].param_type, "string");

        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"id":"bad","entry":"bad.wasm","tools":[{"name":"run","description":"Run","parameters":[{"name":"value","description":"Value","paramType":"path","required":true}]}]}"#
            )
            .is_err()
        );
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"id":"bad","entry":"bad.wasm","tools":[{"name":"run","description":"Run","parameters":[],"unknown":true}]}"#
            )
            .is_err()
        );
    }

    #[test]
    fn ts_plugin_manifest_name_version_optional_is_parsed() {
        let manifest = PluginManifest::parse_manifest_text(
            r#"{"name":"ts-plugin","description":"Loaded by TS schema","author":{"name":"Ada"}}"#,
        )
        .unwrap();
        assert_eq!(manifest.id, "ts-plugin");
        assert_eq!(manifest.version, "0.0.0");
        assert_eq!(manifest.entry, "index.js");
        assert_eq!(manifest.description, "Loaded by TS schema");
        assert_eq!(manifest.author, "Ada");
    }

    #[test]
    fn ts_manifest_components_are_parsed_and_validated() {
        let manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"rich-plugin",
                "commands":{
                    "about":{
                        "source":"./commands/about.md",
                        "description":"About this plugin",
                        "argumentHint":"[topic]",
                        "model":"default",
                        "allowedTools":["Read"]
                    },
                    "inline":{"content":"# Inline command"}
                },
                "agents":["./agents/reviewer.md"],
                "skills":"./skills/reviewer",
                "outputStyles":"./styles/plain.md",
                "hooks":"./hooks/hooks.json",
                "mcpServers":["./mcp.json","./server.mcpb"],
                "lspServers":{"rust":{"command":"rust-analyzer","extensionToLanguage":{"rs":"rust"}}},
                "settings":{"agent":{"model":"sonnet"}},
                "userConfig":{
                    "API_KEY":{
                        "type":"string",
                        "title":"API key",
                        "description":"Credential",
                        "required":true,
                        "sensitive":true
                    }
                },
                "channels":[{
                    "server":"telegram",
                    "displayName":"Telegram",
                    "userConfig":{
                        "CHAT_ID":{
                            "type":"number",
                            "title":"Chat",
                            "description":"Chat id"
                        }
                    }
                }]
            }"##,
        )
        .unwrap();

        assert_eq!(manifest.commands.metadata.len(), 2);
        assert_eq!(manifest.agents, vec!["./agents/reviewer.md"]);
        assert_eq!(manifest.skills, vec!["./skills/reviewer"]);
        assert_eq!(manifest.output_styles, vec!["./styles/plain.md"]);
        assert!(manifest.hooks.is_some());
        assert!(manifest.mcp_servers.is_some());
        assert!(manifest.lsp_servers.is_some());
        assert!(manifest.settings.is_some());
        assert_eq!(manifest.user_config.len(), 1);
        assert_eq!(manifest.channels[0].server, "telegram");
    }

    #[test]
    fn capability_and_ui_declarations_are_parsed_and_merged() {
        let mut plugin_manifest = PluginManifest::parse_manifest_text(
            r#"{
                "name":"poemppt",
                "capabilities":["page","workflow"],
                "ui":{"route":"PoemPPT","title":"PoemPPT","navigation":"product-rail"}
            }"#,
        )
        .unwrap();
        let marketplace_manifest = PluginManifest::parse_manifest_text(
            r#"{
                "name":"poemppt",
                "capabilities":["workflow","command"],
                "ui":{"route":"PoemPPT","icon":"presentation"}
            }"#,
        )
        .unwrap();

        plugin_manifest.supplement_from_marketplace_manifest(&marketplace_manifest);

        assert_eq!(
            plugin_manifest.capabilities,
            vec!["page", "workflow", "command"]
        );
        assert_eq!(plugin_manifest.ui.as_ref().unwrap()["icon"], "presentation");
    }

    #[test]
    fn embedded_native_window_declaration_is_validated() {
        assert!(
            super::validate_ui_declaration(
                &serde_json::json!({"navigation":"product-rail","embed":{"exe":"bin/SideX.exe"}})
            )
            .is_ok()
        );
        for bad in [
            serde_json::json!({"embed":{}}),
            serde_json::json!({"embed":{"exe":""}}),
            serde_json::json!({"embed":"bin/SideX.exe"}),
            serde_json::json!({"embed":{"exe":"a
b"}}),
        ] {
            assert!(super::validate_ui_declaration(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn vscode_sidex_plugin_manifest_parses() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../PoemComputerPlugin/VScodeSidex/plugin.json"
        ))
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let manifest = crate::package::parse_portable_manifest(value.as_object().unwrap()).unwrap();
        let ui = manifest.ui.as_ref().unwrap();
        assert_eq!(ui["embed"]["exe"], "bin/SideX.exe");
        assert_eq!(ui["navigation"], "product-rail");
        assert_eq!(manifest.runtime, crate::package::PluginRuntime::Declarative);
    }

    #[test]
    fn built_page_entry_does_not_require_an_explicit_route() {
        assert!(
            super::validate_ui_declaration(&serde_json::json!({"entry":"web/index.html"})).is_ok()
        );
        assert!(
            super::validate_ui_declaration(
                &serde_json::json!({"entry":"web/index.html","route":7})
            )
            .is_err()
        );
        assert!(super::validate_ui_declaration(&serde_json::json!({"entry":""})).is_err());
        assert!(
            super::validate_ui_declaration(&serde_json::json!({"title":"Missing page"})).is_err()
        );
    }
    #[test]
    fn ui_slots_are_validated() {
        let ok = r#"{"name":"s","ui":{"slots":[{"slot":"settings.api.sidebar.footer","type":"button","id":"imp","label":{"zh-CN":"导入"},"icon":"download","action":{"type":"plugin-request"}}]}}"#;
        assert!(PluginManifest::parse_manifest_text(ok).is_ok());
        for slot in super::UI_SLOT_NAMES {
            let text = format!(
                r#"{{"name":"s","ui":{{"slots":[{{"slot":"{slot}","type":"button","id":"a","label":"x","icon":"sparkles","action":{{"type":"plugin-request"}}}}]}}}}"#
            );
            assert!(PluginManifest::parse_manifest_text(&text).is_ok(), "{slot}");
        }
        for good in [
            r#"{"name":"s","ui":{"dialog":{"title":"D"},"slots":[{"slot":"message.actions","type":"button","id":"a","label":"x","action":{"type":"open-dialog"}}]}}"#,
            r#"{"name":"s","ui":{"route":"R","slots":[{"slot":"rail.footer","type":"button","id":"a","label":"x","action":{"type":"open-page"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"settings.nav.footer","type":"button","id":"a","label":"x","action":{"type":"open-settings","tab":"api"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"rail.footer","type":"button","id":"a","label":"x","action":{"type":"open-external","url":"https://ai.apiclub.top/"}}]}}"#,
        ] {
            assert!(PluginManifest::parse_manifest_text(good).is_ok(), "{good}");
        }
        for bad in [
            r#"{"name":"s","ui":{"slots":[{"slot":"nowhere","type":"button","id":"a","label":"x","action":{"type":"plugin-request"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"settings.api.sidebar.footer","type":"script","id":"a","label":"x","action":{"type":"plugin-request"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"settings.api.sidebar.footer","type":"button","id":"a","label":"x","action":{"type":"shell"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"input.toolbar","type":"button","id":"a","label":"x","action":{"type":"open-dialog"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"input.toolbar","type":"button","id":"a","label":"x","action":{"type":"open-page"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"input.toolbar","type":"button","id":"a","label":"x","action":{"type":"open-settings"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"input.toolbar","type":"button","id":"a","label":"x","action":{"type":"open-external","url":"file:///c:/x"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"input.toolbar","type":"button","id":"a","label":"x","action":{"type":"open-external","url":"javascript:alert(1)"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[{"slot":"input.toolbar","type":"button","id":"a","label":"x","action":{"type":"open-external"}}]}}"#,
            r#"{"name":"s","ui":{"slots":[]}}"#,
        ] {
            assert!(PluginManifest::parse_manifest_text(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn ui_chat_modes_are_validated() {
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"c","ui":{"chatModes":["observe","takeover"]}}"#
            )
            .is_ok()
        );
        for bad in [
            r#"{"name":"c","ui":{"chatModes":[]}}"#,
            r#"{"name":"c","ui":{"chatModes":["always"]}}"#,
            r#"{"name":"c","ui":{"chatModes":["observe","observe"]}}"#,
            r#"{"name":"c","ui":{"chatModes":"observe"}}"#,
        ] {
            assert!(PluginManifest::parse_manifest_text(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn ui_commands_are_validated() {
        let ok = r#"{"name":"c","ui":{"commands":[{"name":"summarize","description":{"zh-CN":"总结","en-US":"Summarize"},"argumentHint":"[focus]"}]}}"#;
        assert!(PluginManifest::parse_manifest_text(ok).is_ok());
        for bad in [
            r#"{"name":"c","ui":{"commands":[{"name":"a b","description":"x"}]}}"#,
            r#"{"name":"c","ui":{"commands":[{"name":"a:b","description":"x"}]}}"#,
            r#"{"name":"c","ui":{"commands":[{"name":"a","description":"x"},{"name":"A","description":"y"}]}}"#,
            r#"{"name":"c","ui":{"commands":[{"name":"a"}]}}"#,
            r#"{"name":"c","ui":{"commands":[{"name":"a","description":"x","run":"rm"}]}}"#,
            r#"{"name":"c","ui":{"commands":[]}}"#,
        ] {
            assert!(PluginManifest::parse_manifest_text(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn ui_declaration_blocks_are_validated() {
        let manifest = PluginManifest::parse_manifest_text(
            r#"{
            "name":"science",
            "capabilities":["page"],
            "ui":{
                "route":"PoemScience",
                "title":"Science",
                "blocks":[
                    {"type":"heading","text":"Research"},
                    {"type":"stat","label":"Papers","value":"12"},
                    {"type":"action","label":"Settings","action":"open-settings"}
                ]
            }
        }"#,
        )
        .unwrap();
        assert_eq!(
            manifest.ui.as_ref().unwrap()["blocks"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert!(PluginManifest::parse_manifest_text(r#"{"name":"bad-ui","ui":{"route":"x","blocks":[{"type":"action","label":"Run","action":"shell"}]}}"#).is_err());
        assert!(PluginManifest::parse_manifest_text(r#"{"name":"bad-link","ui":{"route":"x","blocks":[{"type":"link","label":"Docs","url":"file:///tmp"}]}}"#).is_err());
    }

    #[test]
    fn ts_command_metadata_requires_source_xor_content() {
        let both = PluginManifest::parse_manifest_text(
            r##"{"name":"bad","commands":{"oops":{"source":"./a.md","content":"# A"}}}"##,
        );
        assert!(both.is_err());

        let neither =
            PluginManifest::parse_manifest_text(r#"{"name":"bad","commands":{"oops":{}}}"#);
        assert!(neither.is_err());
    }

    #[test]
    fn ts_dependency_refs_normalize_future_forms() {
        let manifest = PluginManifest::parse_manifest_text(
            r#"{
                "name":"deps",
                "dependencies":[
                    "bare",
                    "qualified@market",
                    "versioned@market@^1.2.3",
                    {"name":"object","marketplace":"other","version":">=1.0, <2.0"}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(
            manifest.dependency_refs,
            vec![
                "bare",
                "qualified@market",
                "versioned@market",
                "object@other"
            ]
        );
    }

    #[test]
    fn marketplace_manifest_supplements_existing_plugin_manifest_like_ts_loader() {
        let mut plugin_manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"merge-plugin",
                "commands":{
                    "about":{
                        "source":"./commands/about.md",
                        "description":"From plugin.json"
                    }
                },
                "agents":"./agents/reviewer.md",
                "skills":"./skills/base",
                "outputStyles":"./styles/base.md",
                "hooks":{"PreToolUse":[{"matcher":"Read"}]}
            }"##,
        )
        .unwrap();
        let marketplace_manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"merge-plugin",
                "commands":{
                    "about":{
                        "source":"./commands/about-market.md",
                        "description":"From marketplace"
                    },
                    "deploy":{"content":"# Deploy"}
                },
                "agents":["./agents/security.md"],
                "skills":["./skills/market"],
                "outputStyles":["./styles/market.md"],
                "hooks":{
                    "PostToolUse":[{"matcher":"Write"}],
                    "PreToolUse":[{"matcher":"Edit"}]
                }
            }"##,
        )
        .unwrap();

        plugin_manifest.supplement_from_marketplace_manifest(&marketplace_manifest);

        assert_eq!(
            plugin_manifest.agents,
            vec!["./agents/reviewer.md", "./agents/security.md"]
        );
        assert_eq!(
            plugin_manifest.skills,
            vec!["./skills/base", "./skills/market"]
        );
        assert_eq!(
            plugin_manifest.output_styles,
            vec!["./styles/base.md", "./styles/market.md"]
        );
        assert_eq!(
            plugin_manifest.commands.metadata["about"]
                .description
                .as_deref(),
            Some("From marketplace")
        );
        assert!(plugin_manifest.commands.metadata.contains_key("deploy"));

        let hooks = plugin_manifest.hooks.unwrap();
        assert_eq!(hooks["PreToolUse"][0]["matcher"], "Edit");
        assert_eq!(hooks["PostToolUse"][0]["matcher"], "Write");
    }

    #[test]
    fn marketplace_manifest_components_conflict_when_not_strict() {
        let mut plugin_manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"conflict-plugin",
                "commands":{"base":{"content":"# Base"}}
            }"##,
        )
        .unwrap();
        let marketplace_manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"conflict-plugin",
                "agents":["./agents/reviewer.md"]
            }"##,
        )
        .unwrap();

        let result = plugin_manifest
            .supplement_from_marketplace_manifest_checked(&marketplace_manifest, false);

        assert!(result.is_err());
        assert!(format!("{}", result.unwrap_err()).contains("conflicting manifests"));
        assert!(plugin_manifest.agents.is_empty());
    }

    #[test]
    fn marketplace_manifest_components_supplement_when_strict() {
        let mut plugin_manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"strict-plugin",
                "commands":{"base":{"content":"# Base"}}
            }"##,
        )
        .unwrap();
        let marketplace_manifest = PluginManifest::parse_manifest_text(
            r##"{
                "name":"strict-plugin",
                "agents":["./agents/reviewer.md"]
            }"##,
        )
        .unwrap();

        plugin_manifest
            .supplement_from_marketplace_manifest_checked(&marketplace_manifest, true)
            .unwrap();

        assert_eq!(plugin_manifest.agents, vec!["./agents/reviewer.md"]);
    }

    #[test]
    fn marketplace_component_paths_reject_traversal_segments() {
        assert!(
            PluginManifest::parse_manifest_text(
                r##"{"name":"escape-agent","agents":["./../outside.md"]}"##
            )
            .is_err()
        );
        assert!(
            PluginManifest::parse_manifest_text(
                r##"{"name":"escape-command","commands":{"x":{"source":"./commands/../x.md"}}}"##
            )
            .is_err()
        );
        assert!(
            PluginManifest::parse_manifest_text(
                r##"{"name":"empty-segment","outputStyles":["./styles//plain.md"]}"##
            )
            .is_err()
        );
    }

    #[test]
    fn marketplace_name_matches_ts_reserved_rules() {
        assert!(validate_marketplace_name("team-tools").is_ok());
        assert!(validate_marketplace_name("inline").is_err());
        assert!(validate_marketplace_name("builtin").is_err());
        assert!(validate_marketplace_name("poem-marketplace-new").is_err());
        assert!(validate_marketplace_name("poemai-plugins").is_ok());
        assert!(is_blocked_official_name("poem\u{0430}i-marketplace"));
        assert!(is_marketplace_auto_update("poemai-plugins", None));
        assert!(!is_marketplace_auto_update("knowledge-work-plugins", None));
        assert!(is_marketplace_auto_update("custom", Some(true)));
    }

    #[test]
    fn official_name_source_matches_ts_source_guard() {
        assert!(
            validate_official_name_source(
                "poemai-plugins",
                "github",
                Some("anthropics/plugins"),
                None
            )
            .is_ok()
        );
        assert!(
            validate_official_name_source(
                "poemai-plugins",
                "github",
                Some("someone/plugins"),
                None
            )
            .is_err()
        );
        assert!(validate_official_name_source("poemai-plugins", "settings", None, None).is_err());
    }

    #[test]
    fn plugin_source_schema_accepts_ts_forms() {
        validate_plugin_source(&serde_json::json!("./local-plugin")).unwrap();
        validate_plugin_source(&serde_json::json!({
            "source":"github",
            "repo":"owner/repo",
            "sha":"0123456789abcdef0123456789abcdef01234567"
        }))
        .unwrap();
        validate_plugin_source(&serde_json::json!({
            "source":"git-subdir",
            "url":"https://github.com/owner/repo",
            "path":"plugins/tool"
        }))
        .unwrap();
        validate_plugin_source(&serde_json::json!({
            "source":"github",
            "repo":"owner/repo",
            "sha":"ABC"
        }))
        .unwrap_err();
    }

    #[test]
    fn manifest_validation_rejects_empty() {
        assert!(PluginManifest::new("", "1.0.0", "e.js", vec![]).is_err());
        assert!(PluginManifest::new("x", "", "e.js", vec![]).is_err());
        assert!(PluginManifest::new("x", "1.0.0", "", vec![]).is_err());
    }

    #[test]
    fn required_capabilities_are_preserved_and_checked_across_manifest_formats() {
        let m = PluginManifest::parse_manifest_text(
            r#"{"name":"cap-test","requiredCapabilities":["sdk:1","method:chat.send"]}"#,
        )
        .unwrap();
        assert_eq!(m.required_capabilities, vec!["sdk:1", "method:chat.send"]);
        assert!(m.validate_host_compatibility("1.5.0").is_ok());
        let future = PluginManifest::parse_manifest_text(
            r#"{"name":"cap-test","requiredCapabilities":["method:future.api"]}"#,
        )
        .unwrap();
        assert!(
            future
                .validate_host_compatibility("1.5.0")
                .unwrap_err()
                .to_string()
                .contains("future.api")
        );
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"cap-test","requiredCapabilities":["sdk:1","sdk:1"]}"#
            )
            .is_err()
        );
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"cap-test","requiredCapabilities":"sdk:1"}"#
            )
            .is_err()
        );
        let portable=PluginManifest::parse_manifest_text(r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"cap-test","version":"1.0.0","extensions":{"com.poem":{"apiVersion":"1","requiredCapabilities":["method:chat.send"]}}}"#).unwrap();
        assert_eq!(portable.required_capabilities, vec!["method:chat.send"]);
        let toml=crate::discovery::parse_toml_manifest("id = \"cap-test\"\nversion = \"1.0.0\"\nentry = \"main.wasm\"\nrequiredCapabilities = [\"sdk:1\"]").unwrap();
        assert_eq!(toml.required_capabilities, vec!["sdk:1"]);
        assert!(crate::discovery::parse_toml_manifest("id='cap-test'\nversion='1.0.0'\nentry='main.wasm'\nrequiredCapabilities=['sdk:1',42]").is_err());
        let table=crate::discovery::parse_toml_manifest("[plugin]\nid='cap-test'\nversion='1.0.0'\nentry='main.wasm'\nrequiredCapabilities=[\n'sdk:1', # comment\n'method:chat.send',\n]\n[dependencies]\nbase='^1.0'").unwrap();
        assert_eq!(
            table.required_capabilities,
            vec!["sdk:1", "method:chat.send"]
        );
        assert_eq!(table.dependencies["base"], "^1.0");
        assert!(
            crate::discovery::parse_toml_manifest(
                "id='a'\nid='b'\nversion='1.0.0'\nentry='main.wasm'"
            )
            .is_err()
        );
    }
    #[test]
    fn version_ranges_and_host_requirements_are_enforced() {
        assert_eq!(
            compare_versions("4294967296.0.0", "1.0.0"),
            std::cmp::Ordering::Greater
        );
        assert!(!is_valid_version("18446744073709551616.0.0"));
        assert!(!is_valid_version("01.0.0"));
        assert_eq!(
            compare_versions("1.0.0-rc.1", "1.0.0"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            compare_versions("1.0.0+first", "1.0.0+second"),
            std::cmp::Ordering::Equal
        );
        let m=PluginManifest::parse_manifest_text(r#"{"name":"test","minHostVersion":"2.0","dependencies":["render@^2.0.0",{"name":"base","version":">=1.0, <2.0"}]}"#).unwrap();
        assert_eq!(m.dependencies["render"], "^2.0.0");
        assert!(m.validate_host_compatibility("1.9.9").is_err());
        assert!(m.validate_host_compatibility("2.0.0").is_ok());
        assert!(!dependency_version_matches("1.0.0", &m.dependencies["render"]).unwrap());
        assert!(!dependency_version_matches("2.0.0", &m.dependencies["base"]).unwrap());
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"test","dependencies":[{"name":"base","version":"ignored"}]}"#
            )
            .is_err()
        );
        let portable=PluginManifest::parse_manifest_text(r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"portable","version":"1.0.0","extensions":{"com.poem":{"apiVersion":"1","minHostVersion":"3.0.0","dependencies":["render@^2.0.0"]}}}"#).unwrap();
        assert_eq!(portable.dependencies["render"], "^2.0.0");
        assert!(portable.validate_host_compatibility("2.9.9").is_err());
    }
    #[test]
    fn manifest_validation_rejects_bad_version() {
        assert!(PluginManifest::new("x", "abc", "e.js", vec![]).is_err());
        assert!(PluginManifest::new("x", "1", "e.js", vec![]).is_ok());
        assert!(PluginManifest::new("x", "1.2.3", "e.js", vec![]).is_ok());
    }

    #[test]
    fn plugin_identifier_roundtrip() {
        let parsed = parse_plugin_identifier("tool@official");
        assert_eq!(parsed.name, "tool");
        assert_eq!(parsed.marketplace.as_deref(), Some("official"));
        assert_eq!(
            build_plugin_id(&parsed.name, parsed.marketplace.as_deref()),
            "tool@official"
        );
        assert!(is_official_marketplace_name(parsed.marketplace.as_deref()));
    }

    #[test]
    fn plugin_policy_audit_blocks_bad_entries() {
        let m = PluginManifest::new("danger", "1.0.0", "index.js", vec!["shell".into()])
            .unwrap()
            .with_min_host_version("2.0.0");
        let audit = audit_plugin_policy(&m, "1.0.0", &["blocked".into()]);
        assert!(!audit.allowed);
        assert_eq!(audit.issues.len(), 2);
    }

    #[test]
    fn version_compare() {
        assert_eq!(
            compare_versions("1.0.0", "1.0.0"),
            std::cmp::Ordering::Equal
        );
        assert_eq!(
            compare_versions("1.0.1", "1.0.0"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(compare_versions("0.9.0", "1.0.0"), std::cmp::Ordering::Less);
        assert_eq!(
            compare_versions("2.0", "1.9.9"),
            std::cmp::Ordering::Greater
        );
    }

    #[test]
    fn manifest_permission_check() {
        let m = PluginManifest::new("x", "1.0.0", "e.js", vec!["fs".into(), "net".into()]).unwrap();
        assert!(m.has_permission("fs"));
        assert!(!m.has_permission("shell"));
    }

    #[test]
    fn manifest_dependencies() {
        let mut deps = BTreeMap::new();
        deps.insert("core".to_string(), "1.0.0".to_string());
        let m = PluginManifest::new("x", "1.0.0", "e.js", vec![])
            .unwrap()
            .with_dependencies(deps);
        assert_eq!(m.dependency_count(), 1);
    }

    #[test]
    fn optional_dependencies_parse_validate_and_preserve_package_formats() {
        let json = r#"{"name":"optional-app","optionalDependencies":{"provider":"^2.0"}}"#;
        let manifest = PluginManifest::parse_manifest_text(json).unwrap();
        assert_eq!(manifest.optional_dependencies["provider"], "^2.0");
        let toml=crate::discovery::parse_toml_manifest("[plugin]\nid='optional-app'\nversion='1.0.0'\nentry='main.wasm'\n[optionalDependencies]\nprovider='^2.0'").unwrap();
        assert_eq!(toml.optional_dependencies, manifest.optional_dependencies);
        let portable=PluginManifest::parse_manifest_text(r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"optional-app","version":"1.0.0","extensions":{"com.poem":{"apiVersion":"1","optionalDependencies":{"provider":"^2.0"}}}}"#).unwrap();
        assert_eq!(
            portable.optional_dependencies,
            manifest.optional_dependencies
        );
        let package = crate::pvix::PvixManifest::from_plugin_manifest(&manifest);
        let encoded = serde_json::to_value(&package).unwrap();
        assert_eq!(encoded["optionalDependencies"]["provider"], "^2.0");
        assert_eq!(
            serde_json::from_value::<crate::pvix::PvixManifest>(encoded)
                .unwrap()
                .optional_dependencies,
            manifest.optional_dependencies
        );
        for invalid in [
            r#"{"name":"app","optionalDependencies":{"provider":"nonsense"}}"#,
            r#"{"name":"app","optionalDependencies":{"app":"*"}}"#,
            r#"{"name":"app","dependencies":["provider"],"optionalDependencies":{"provider":"*"}}"#,
            r#"{"name":"app","optionalDependencies":["provider"]}"#,
        ] {
            assert!(
                PluginManifest::parse_manifest_text(invalid).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn manifest_with_details() {
        let m = PluginManifest::with_details(
            "test",
            "1.0.0",
            "index.js",
            vec!["fs".into()],
            "A test plugin",
            "Author",
        )
        .unwrap();
        assert_eq!(m.description, "A test plugin");
        assert_eq!(m.author, "Author");
    }

    #[test]
    fn manifest_tags() {
        let m = PluginManifest::new("x", "1.0.0", "e.js", vec![])
            .unwrap()
            .with_tags(vec!["utility".into(), "official".into()]);
        assert!(m.has_tag("utility"));
        assert!(!m.has_tag("experimental"));
    }
}

#[cfg(test)]
mod activation_tests {
    use super::*;
    #[test]
    fn command_mcp_activation_names_are_local_bounded_and_unique() {
        for targets in [
            serde_json::json!([""]),
            serde_json::json!(["other:host"]),
            serde_json::json!(["../host"]),
            serde_json::json!(["host", "HOST"]),
            serde_json::json!([3]),
            serde_json::json!("host"),
            serde_json::json!(vec!["x"; 17]),
        ] {
            let source = serde_json::json!({"name":"demo","commands":{"office":{"content":"Office", "activateMcp":targets}}});
            assert!(PluginManifest::parse_manifest_text(&source.to_string()).is_err());
        }
        let source = serde_json::json!({"name":"demo","commands":{"office":{"content":"Office", "activateMcp":["office-host"]}}});
        assert_eq!(
            PluginManifest::parse_manifest_text(&source.to_string())
                .unwrap()
                .commands
                .metadata["office"]
                .activate_mcp,
            ["office-host"]
        );
    }
    #[test]
    fn manifest_budget_bounds_reader_and_direct_parser() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("plugin.json");
        let bom = "\u{feff}{\"name\":\"windows-manifest\"}";
        std::fs::write(&path, bom).unwrap();
        assert!(read_manifest_text(&path).unwrap().starts_with('{'));
        assert_eq!(
            PluginManifest::parse_manifest_text(bom).unwrap().id,
            "windows-manifest"
        );
        assert_eq!(
            crate::discovery::parse_toml_manifest(
                "\u{feff}id = 'windows-toml'\nversion = '1.0.0'\nentry = 'index.js'"
            )
            .unwrap()
            .id,
            "windows-toml"
        );
        std::fs::write(&path, " ".repeat(MAX_PLUGIN_MANIFEST_BYTES)).unwrap();
        assert_eq!(
            read_manifest_text(&path).unwrap().len(),
            MAX_PLUGIN_MANIFEST_BYTES
        );
        let oversized = " ".repeat(MAX_PLUGIN_MANIFEST_BYTES + 1);
        std::fs::write(&path, &oversized).unwrap();
        assert!(
            read_manifest_text(&path)
                .unwrap_err()
                .to_string()
                .contains("exceeds 8 MiB")
        );
        assert!(
            PluginManifest::parse_manifest_text(&oversized)
                .unwrap_err()
                .to_string()
                .contains("exceeds 8 MiB")
        );
        assert!(
            crate::discovery::parse_toml_manifest(&oversized)
                .unwrap_err()
                .to_string()
                .contains("exceeds 8 MiB")
        );
        std::fs::write(&path, [0xff]).unwrap();
        assert!(
            read_manifest_text(&path)
                .unwrap_err()
                .to_string()
                .contains("not UTF-8")
        );
    }
    #[test]
    fn command_admission_rejects_invalid_and_case_colliding_names() {
        for name in [
            "",
            "/office",
            "bad name",
            "office\n",
            ":office",
            "office:",
            "team::office",
            "办公",
        ] {
            let source =
                serde_json::json!({"name":"demo","commands":{(name):{"content":"Office"}}});
            assert!(
                PluginManifest::parse_manifest_text(&source.to_string()).is_err(),
                "{name:?}"
            );
        }
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"demo","commands":{"office":{"content":"a"},"Office":{"content":"b"}}}"#
            )
            .is_err()
        );
        for length in [155, 156] {
            let name = "a".repeat(length);
            let source =
                serde_json::json!({"name":"demo","commands":{(name):{"content":"Office"}}});
            assert_eq!(
                PluginManifest::parse_manifest_text(&source.to_string()).is_ok(),
                length == 155
            );
        }
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"demo","commands":{"team:office_v2@local":{"content":"Office"}}}"#
            )
            .is_ok()
        );
    }
    #[test]
    fn portable_extensions_require_schema_before_legacy_parsing() {
        for extensions in [
            serde_json::json!({"com.poem":{"commands":{"office":{"content":"Office"}}}}),
            serde_json::json!({"com.openai":{"skills":["./skills"]}}),
            Value::Null,
        ] {
            let mut value =
                serde_json::json!({"name":"office","version":"1.0.0","extensions":extensions});
            let error = PluginManifest::parse_manifest_text(&value.to_string())
                .unwrap_err()
                .to_string();
            assert!(error.contains("missing $schema"));
            assert!(error.contains(crate::package::AGENT_PLUGIN_SCHEMA));
            value["$schema"] = Value::String(crate::package::AGENT_PLUGIN_SCHEMA.into());
            if value["extensions"].is_object() {
                assert!(PluginManifest::parse_manifest_text(&value.to_string()).is_ok());
            }
        }
        assert!(
            PluginManifest::parse_manifest_text(
                r#"{"name":"legacy","commands":{"office":{"content":"Office"}}}"#
            )
            .is_ok()
        );
    }
    #[test]
    fn only_explicit_software_autostarts_and_ui_mcp_skill_stay_on_demand() {
        for (extra, software) in [
            (r#""type":"software""#, true),
            (r#""ui":{"route":"Demo"}"#, false),
            (r#""type":"mcp","ui":{"route":"Demo"}"#, false),
            (r#""type":"skill""#, false),
            (r#""skills":["./skills"]"#, false),
        ] {
            let manifest = PluginManifest::parse_manifest_text(&format!(
                r#"{{"name":"demo","version":"1.0.0",{extra}}}"#
            ))
            .unwrap();
            assert_eq!(manifest.software, software);
        }
    }

    fn portable_with_i18n(i18n: &str) -> String {
        format!(
            r#"{{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"demo","version":"1.0.0","description":"Original description",
            "extensions":{{"com.poem":{{"apiVersion":"1","type":"software","i18n":{i18n}}}}}}}"#
        )
    }

    #[test]
    fn i18n_is_read_from_the_portable_poem_extension_and_the_legacy_top_level() {
        let m = PluginManifest::parse_manifest_text(&portable_with_i18n(
            r#"{"zh-CN":{"name":"演示","description":"中文说明"},"en":{"description":"English text"}}"#,
        ))
        .unwrap();
        assert_eq!(m.i18n.len(), 2);
        assert_eq!(m.i18n["zh-CN"].name.as_deref(), Some("演示"));
        assert_eq!(m.i18n["en"].name, None);

        let legacy = PluginManifest::parse_manifest_text(
            r#"{"id":"legacy-demo","version":"1.0.0","description":"Original","i18n":{"ja":{"description":"日本語"}}}"#,
        )
        .unwrap();
        assert_eq!(legacy.localized("ja").1, "日本語");
        assert!(
            PluginManifest::parse_manifest_text(r#"{"id":"plain","version":"1.0.0"}"#)
                .unwrap()
                .i18n
                .is_empty()
        );
    }

    #[test]
    fn localized_prefers_exact_then_same_language_then_english_then_original() {
        let m = PluginManifest::parse_manifest_text(&portable_with_i18n(
            r#"{"zh-CN":{"name":"演示","description":"简体说明"},"en":{"name":"Demo","description":"English"},"pt":{"description":"Português"}}"#,
        ))
        .unwrap();
        assert_eq!(
            m.localized("zh-CN"),
            (Some("演示".into()), "简体说明".into())
        );
        // 大小写、下划线写法都认
        assert_eq!(m.localized("zh_cn").1, "简体说明");
        // 同语种回退：繁体请求用到简体文案，比英文更接近
        assert_eq!(m.localized("zh-TW").1, "简体说明");
        // 没有该语言：英文
        assert_eq!(
            m.localized("de-DE"),
            (Some("Demo".into()), "English".into())
        );
        // 区域变体匹配到只写了语种的条目
        assert_eq!(m.localized("pt-BR").1, "Português");
        // 单项缺失只回退那一项：pt 没写名称，名称取英文
        assert_eq!(m.localized("pt-BR").0.as_deref(), Some("Demo"));
        // 空语言：英文
        assert_eq!(m.localized("").1, "English");
    }

    #[test]
    fn localized_without_any_translation_keeps_the_original_text() {
        let m = PluginManifest::parse_manifest_text(
            r#"{"id":"plain","version":"1.0.0","description":"Only original"}"#,
        )
        .unwrap();
        assert_eq!(m.localized("zh-CN"), (None, "Only original".into()));
    }

    #[test]
    fn localized_ignores_blank_translations_instead_of_showing_empty_text() {
        let m = PluginManifest::parse_manifest_text(&portable_with_i18n(
            r#"{"zh-CN":{"name":"  ","description":""}}"#,
        ))
        .unwrap();
        assert_eq!(m.localized("zh-CN"), (None, "Original description".into()));
    }

    #[test]
    fn i18n_rejects_malformed_declarations_instead_of_silently_ignoring_them() {
        for bad in [
            r#"["zh-CN"]"#,
            r#"{"zh-CN":"text"}"#,
            r#"{"zh-CN":{"title":"typo"}}"#,
            r#"{"zh-CN":{"name":3}}"#,
            r#"{"zh CN":{"name":"x"}}"#,
            r#"{"../etc":{"name":"x"}}"#,
            r#"{"zh-CN":{"name":"a"},"zh_cn":{"name":"b"}}"#,
        ] {
            assert!(
                PluginManifest::parse_manifest_text(&portable_with_i18n(bad)).is_err(),
                "should reject {bad}"
            );
        }
        let long = "x".repeat(513);
        assert!(
            PluginManifest::parse_manifest_text(&portable_with_i18n(&format!(
                r#"{{"en":{{"description":"{long}"}}}}"#
            )))
            .is_err()
        );
    }

    #[test]
    fn shipped_plugin_manifests_carry_valid_translations_for_both_app_languages() {
        for (file, zh_name) in [("computeruse", "电脑操控"), ("apiclub", "apiclub")] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../PoemComputerPlugin")
                .join(file)
                .join("plugin.json");
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            }; // 仓库外构建时没有插件源码，不算失败
            let manifest = PluginManifest::parse_manifest_text(&text)
                .unwrap_or_else(|e| panic!("{file}: {e}"));
            let (zh_n, zh_d) = manifest.localized("zh-CN");
            let (en_n, en_d) = manifest.localized("en-US");
            assert_eq!(zh_n.as_deref(), Some(zh_name), "{file} zh name");
            assert!(
                !zh_d.is_empty() && !en_d.is_empty() && zh_d != en_d,
                "{file} descriptions must differ per language"
            );
            assert!(en_n.is_some(), "{file} en name");
            // 繁体、日文等没有专门翻译的语言：回退到英文，而不是显示空或中文
            assert_eq!(manifest.localized("ja-JP").1, en_d, "{file} fallback");
        }
    }

    // ---- ui declaration edge cases

    /// A valid button slot with some fields replaced.
    fn ui_slot(overrides: &[(&str, Value)]) -> Value {
        let mut slot = serde_json::json!({
            "slot": "rail.footer",
            "type": "button",
            "id": "a",
            "label": "x",
            "action": {"type": "plugin-request"}
        });
        for (key, value) in overrides {
            slot[*key] = value.clone();
        }
        slot
    }

    /// Whether a single slot inside an otherwise valid `ui` declaration is accepted.
    fn slot_ok(slot: Value) -> bool {
        validate_ui_declaration(&serde_json::json!({"route": "R", "slots": [slot]})).is_ok()
    }

    #[test]
    fn ui_slot_label_object_and_string_limits() {
        let entries = |n: usize| -> Value {
            Value::Object(
                (0..n)
                    .map(|i| (format!("l{i}"), serde_json::json!("x")))
                    .collect(),
            )
        };
        assert!(slot_ok(ui_slot(&[("label", entries(32))])));
        assert!(!slot_ok(ui_slot(&[("label", entries(33))])));
        assert!(!slot_ok(ui_slot(&[("label", serde_json::json!({}))])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!({"en-US": ""})
        )])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!({"en-US": "   "})
        )])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!({"en-US": "ok", "zh-CN": ""})
        )])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!({"en-US": 5})
        )])));
        assert!(!slot_ok(ui_slot(&[("label", serde_json::json!(""))])));
        assert!(slot_ok(ui_slot(&[(
            "label",
            serde_json::json!("a".repeat(80))
        )])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!("a".repeat(81))
        )])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!("a\u{7}b")
        )])));
        assert!(!slot_ok(ui_slot(&[("label", serde_json::json!("a\nb"))])));
        assert!(!slot_ok(ui_slot(&[(
            "label",
            serde_json::json!({"en-US": "a\u{1b}[0m"})
        )])));
    }

    #[test]
    fn ui_slot_order_bounds_are_inclusive_at_plus_minus_1000() {
        for order in [-1000, -1, 0, 1, 1000] {
            assert!(
                slot_ok(ui_slot(&[("order", serde_json::json!(order))])),
                "{order}"
            );
        }
        for order in [
            serde_json::json!(-1001),
            serde_json::json!(1001),
            serde_json::json!(i64::MAX),
        ] {
            assert!(!slot_ok(ui_slot(&[("order", order.clone())])), "{order}");
        }
        for order in [
            serde_json::json!(1.5),
            serde_json::json!("10"),
            serde_json::json!(null),
        ] {
            assert!(!slot_ok(ui_slot(&[("order", order.clone())])), "{order}");
        }
    }

    #[test]
    fn ui_slot_count_and_ids_are_bounded_and_unique() {
        let many = |n: usize| -> Vec<Value> {
            (0..n)
                .map(|i| ui_slot(&[("id", serde_json::json!(format!("a{i}")))]))
                .collect()
        };
        assert!(
            validate_ui_declaration(&serde_json::json!({"route": "R", "slots": many(16)})).is_ok()
        );
        assert!(
            validate_ui_declaration(&serde_json::json!({"route": "R", "slots": many(17)})).is_err()
        );

        // A duplicate id is rejected even when the two slots sit in different containers.
        let duplicate = vec![
            ui_slot(&[("id", serde_json::json!("same"))]),
            ui_slot(&[
                ("id", serde_json::json!("same")),
                ("slot", serde_json::json!("sidebar.footer")),
            ]),
        ];
        assert!(
            validate_ui_declaration(&serde_json::json!({"route": "R", "slots": duplicate}))
                .is_err()
        );

        assert!(slot_ok(ui_slot(&[(
            "id",
            serde_json::json!("a".repeat(32))
        )])));
        assert!(!slot_ok(ui_slot(&[(
            "id",
            serde_json::json!("a".repeat(33))
        )])));
        assert!(!slot_ok(ui_slot(&[("id", serde_json::json!("a b"))])));
    }

    #[test]
    fn every_ui_slot_icon_is_accepted_and_others_rejected() {
        for icon in super::UI_SLOT_ICONS {
            assert!(
                slot_ok(ui_slot(&[("icon", serde_json::json!(icon))])),
                "{icon}"
            );
        }
        assert!(!slot_ok(ui_slot(&[("icon", serde_json::json!("nope"))])));
        assert!(!slot_ok(ui_slot(&[(
            "icon",
            serde_json::json!("Download")
        )])));
        assert!(!slot_ok(ui_slot(&[("icon", serde_json::json!(42))])));
    }

    #[test]
    fn open_external_url_edge_cases() {
        let external = |url: Value| {
            ui_slot(&[(
                "action",
                serde_json::json!({"type": "open-external", "url": url}),
            )])
        };
        assert!(slot_ok(external(serde_json::json!("https://a.example/x"))));
        assert!(slot_ok(external(serde_json::json!("http://a.example/"))));

        let at_limit = format!("https://{}", "a".repeat(2040));
        assert_eq!(at_limit.len(), 2048);
        assert!(slot_ok(external(serde_json::json!(at_limit))));
        let over_limit = format!("https://{}", "a".repeat(2041));
        assert!(!slot_ok(external(serde_json::json!(over_limit))));

        for bad in [
            "https://a.example/x y",
            "https://a.example/\t",
            "https://a.example/\n",
            " https://a.example/",
            "ftp://a.example/",
            "HTTPS://a.example/",
            "javascript:alert(1)",
            "",
        ] {
            assert!(!slot_ok(external(serde_json::json!(bad))), "{bad:?}");
        }
    }

    #[test]
    fn open_settings_tab_rejects_invalid_characters() {
        let settings = |tab: Value| {
            ui_slot(&[
                ("slot", serde_json::json!("settings.nav.footer")),
                (
                    "action",
                    serde_json::json!({"type": "open-settings", "tab": tab}),
                ),
            ])
        };
        assert!(slot_ok(settings(serde_json::json!("api-keys_1"))));
        assert!(slot_ok(settings(serde_json::json!("a".repeat(32)))));
        assert!(!slot_ok(settings(serde_json::json!("a".repeat(33)))));
        for bad in ["a b", "a/b", "a.b", "../x", "tab;rm", "中文", ""] {
            assert!(!slot_ok(settings(serde_json::json!(bad))), "{bad}");
        }
        assert!(!slot_ok(settings(serde_json::json!(7))));
    }

    #[test]
    fn open_dialog_and_open_page_need_their_target_even_when_slots_exist() {
        let dialog_slot = ui_slot(&[("action", serde_json::json!({"type": "open-dialog"}))]);
        assert!(
            validate_ui_declaration(&serde_json::json!({"slots": [dialog_slot.clone()]})).is_err()
        );
        assert!(
            validate_ui_declaration(
                &serde_json::json!({"dialog": "yes", "slots": [dialog_slot.clone()]})
            )
            .is_err()
        );
        assert!(
            validate_ui_declaration(
                &serde_json::json!({"dialog": {"title": "D"}, "slots": [dialog_slot]})
            )
            .is_ok()
        );

        let page_slot = ui_slot(&[("action", serde_json::json!({"type": "open-page"}))]);
        assert!(
            validate_ui_declaration(&serde_json::json!({"slots": [page_slot.clone()]})).is_err()
        );
        assert!(
            validate_ui_declaration(&serde_json::json!({"route": "R", "slots": [page_slot]}))
                .is_ok()
        );
    }

    #[test]
    fn ui_command_limits_descriptions_and_argument_hints() {
        let commands = |n: usize| -> Value {
            (0..n)
                .map(|i| serde_json::json!({"name": format!("c{i}"), "description": "x"}))
                .collect()
        };
        assert!(validate_ui_declaration(&serde_json::json!({"commands": commands(32)})).is_ok());
        assert!(validate_ui_declaration(&serde_json::json!({"commands": commands(33)})).is_err());

        let with_name =
            |name: Value| serde_json::json!({"commands": [{"name": name, "description": "x"}]});
        assert!(validate_ui_declaration(&with_name(serde_json::json!("a".repeat(32)))).is_ok());
        assert!(validate_ui_declaration(&with_name(serde_json::json!("a".repeat(33)))).is_err());

        let with_description = |description: Value| serde_json::json!({"commands": [{"name": "a", "description": description}]});
        assert!(
            validate_ui_declaration(&with_description(serde_json::json!({"en-US": ""}))).is_err()
        );
        assert!(
            validate_ui_declaration(&with_description(
                serde_json::json!({"en-US": "  ", "zh-CN": "ok"})
            ))
            .is_err()
        );
        assert!(validate_ui_declaration(&with_description(serde_json::json!({}))).is_err());
        assert!(
            validate_ui_declaration(&with_description(serde_json::json!({"en-US": 1}))).is_err()
        );
        assert!(validate_ui_declaration(&with_description(serde_json::json!(""))).is_err());
        assert!(
            validate_ui_declaration(&with_description(serde_json::json!("x".repeat(201)))).is_err()
        );
        assert!(
            validate_ui_declaration(&with_description(serde_json::json!("x".repeat(200)))).is_ok()
        );

        let with_hint = |hint: Value| serde_json::json!({"commands": [{"name": "a", "description": "x", "argumentHint": hint}]});
        assert!(validate_ui_declaration(&with_hint(serde_json::json!("[focus]"))).is_ok());
        assert!(validate_ui_declaration(&with_hint(serde_json::json!("h".repeat(80)))).is_ok());
        assert!(validate_ui_declaration(&with_hint(serde_json::json!("h".repeat(81)))).is_err());
        assert!(validate_ui_declaration(&with_hint(serde_json::json!("a\u{1b}[0m"))).is_err());
        assert!(validate_ui_declaration(&with_hint(serde_json::json!("a\tb"))).is_err());
        assert!(validate_ui_declaration(&with_hint(serde_json::json!(5))).is_err());
    }

    #[test]
    fn chat_modes_reject_non_string_items_and_are_accepted_alone() {
        for bad in [
            serde_json::json!([1]),
            serde_json::json!([null]),
            serde_json::json!([["observe"]]),
            serde_json::json!([true]),
            serde_json::json!(["observe", 2]),
            serde_json::json!({"observe": true}),
        ] {
            assert!(
                validate_ui_declaration(&serde_json::json!({"chatModes": bad.clone()})).is_err(),
                "{bad}"
            );
        }
        // A ui block that carries only chatModes satisfies the "requires route/entry/slots/commands/chatModes" rule.
        assert!(validate_ui_declaration(&serde_json::json!({"chatModes": ["takeover"]})).is_ok());
        assert!(
            PluginManifest::parse_manifest_text(r#"{"name":"c","ui":{"chatModes":["observe"]}}"#)
                .is_ok()
        );
        assert!(validate_ui_declaration(&serde_json::json!({"chatModes": []})).is_err());
    }
}
