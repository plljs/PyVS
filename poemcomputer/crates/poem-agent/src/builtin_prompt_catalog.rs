//! Source-attributed prompt selection. References are never implicit authority.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Deserialize, Serialize)]
pub struct Fragment {
    pub id: String,
    pub family: String,
    pub kind: String,
    pub target: String,
    pub status: String,
    pub reason: String,
    pub variant: String,
    pub text: String,
    pub raw: String,
    pub variables: Vec<String>,
    #[serde(default)]
    pub literal_placeholders: Vec<String>,
    pub rewrites: Vec<String>,
    pub sha256: String,
    pub model: Option<String>,
    #[serde(default)]
    pub gates: Vec<String>,
    #[serde(default)]
    pub original_variables: Vec<String>,
    #[serde(default)]
    pub excluded_segments: Vec<serde_json::Value>,
    #[serde(default)]
    pub consumer_variants: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub parameter_fields: Vec<String>,
    #[serde(default)]
    pub reference_bindings: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub reference_example_inputs: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Catalog {
    fragments: Vec<Fragment>,
}

pub fn fragments() -> &'static [Fragment] {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    // A missing or damaged data file must degrade to "no built-in prompt
    // fragments" instead of panicking: a panic here used to take down the
    // calling worker and leave GUI requests (e.g. settings save) hanging.
    &CATALOG
        .get_or_init(|| {
            let loaded = poem_runtime_data::read_data_string("builtin_prompts/catalog.json")
                .and_then(|text| serde_json::from_str::<Catalog>(&text).map_err(|error| error.to_string()));
            match loaded {
                Ok(catalog) => catalog,
                Err(error) => {
                    eprintln!("[builtin-prompts] prompt catalog unavailable, continuing without it: {error}");
                    Catalog { fragments: Vec::new() }
                }
            }
        })
        .fragments
}

#[derive(Debug, Default, Serialize)]
pub struct Assembly {
    pub text: String,
    pub selected: Vec<String>,
    pub omitted: Vec<(String, String)>,
}

/// Budget whole fragments, preserving the identity and reason of every omission.
pub fn assemble(model: &str, kind: &str, target: &str, max_chars: usize) -> Assembly {
    assemble_variant(model, kind, target, "standard", max_chars)
}

pub fn assemble_variant(
    model: &str,
    kind: &str,
    target: &str,
    variant: &str,
    max_chars: usize,
) -> Assembly {
    assemble_with_context(
        model,
        kind,
        target,
        variant,
        max_chars,
        &PromptContext::default(),
    )
}

/// Only host code constructs this snapshot; source text cannot assert its own state.
#[derive(Debug, Default, Clone)]
pub struct PromptContext {
    pub facts: std::collections::BTreeSet<String>,
    pub values: std::collections::BTreeMap<String, String>,
}

impl PromptContext {
    pub fn fact(mut self, fact: impl Into<String>) -> Self {
        self.facts.insert(fact.into());
        self
    }
    pub fn value(mut self, name: &str, value: impl ToString) -> Self {
        self.values.insert(
            format!("host.{}", name.trim_start_matches("host.")),
            value.to_string(),
        );
        self
    }
    pub fn tools(mut self, tools: &[poem_api::ToolDefinition]) -> Self {
        self.facts.insert(
            if cfg!(windows) {
                "platform:windows"
            } else {
                "platform:unix"
            }
            .into(),
        );
        for tool in tools {
            self.facts.insert(format!("tool:{}", tool.name));
            if !tool.name.starts_with("mcp__") {
                if let Ok(schema) =
                    serde_json::from_str::<serde_json::Value>(&tool.input_schema_json)
                {
                    if schema["type"] == "object" {
                        self.facts
                            .insert(format!("native_schema:{}:object", tool.name));
                        if tool.name == "ListAgents"
                            && schema["properties"]
                                .as_object()
                                .is_some_and(|fields| fields.is_empty())
                            && schema["additionalProperties"] == false
                        {
                            self.facts.insert("native_schema:agent_status".into());
                        }
                        if tool.name == "ReadAgentEvents"
                            && schema["properties"]["cursor"]["type"] == "integer"
                            && schema["properties"]["cursor"]["minimum"] == 0
                            && schema["properties"]["limit"]["type"] == "integer"
                            && schema["properties"]["limit"]["minimum"] == 1
                            && schema["properties"]["limit"]["maximum"] == 1000
                        {
                            self.facts.insert("native_schema:agent_events".into());
                        }
                        if tool.name == "WaitAgent"
                            && schema["properties"]["agent_id"]["type"] == "string"
                            && schema["properties"]["timeout_ms"]["type"] == "integer"
                            && schema["properties"]["timeout_ms"]["minimum"] == 0
                            && schema["properties"]["timeout_ms"]["maximum"] == 30000
                        {
                            self.facts.insert("native_schema:agent_wait".into());
                        }
                        if matches!(
                            tool.name.as_str(),
                            "McpReadResource" | "ReadMcpResourceTool"
                        ) && schema["properties"]["uri"]["type"] == "string"
                        {
                            self.facts.insert("native_schema:mcp_resource_read".into());
                        }
                    }
                    if let Some(properties) = schema["properties"].as_object() {
                        for (field, property) in properties {
                            if let Some(kind) = property["type"].as_str() {
                                self.facts
                                    .insert(format!("native_schema:{}:{field}:{kind}", tool.name));
                            }
                        }
                    }
                }
            }
            if matches!(tool.name.as_str(), "Bash" | "PowerShell") {
                if let Ok(schema) =
                    serde_json::from_str::<serde_json::Value>(&tool.input_schema_json)
                {
                    if schema["properties"]["run_in_background"]["type"] == "boolean" {
                        self.facts
                            .insert(format!("parameter:{}:run_in_background", tool.name));
                    }
                }
            }
        }
        let browser = tools
            .iter()
            .filter(|tool| {
                tool.name.starts_with("mcp__")
                    && ["browser", "chrome", "playwright"]
                        .iter()
                        .any(|word| tool.name.to_ascii_lowercase().contains(word))
            })
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>();
        if !browser.is_empty() {
            self.facts.insert("capability:browser".into());
            self.values
                .insert("host.browser_tool_names".into(), browser.join(", "));
        }
        if tools.iter().any(|tool| {
            tool.name.starts_with("mcp__")
                && ["artifact", "document", "canvas"]
                    .iter()
                    .any(|word| tool.name.to_ascii_lowercase().contains(word))
        }) {
            self.facts.insert("capability:artifact".into());
        }
        self.values.insert(
            "host.tool_names".into(),
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
        let shell = if cfg!(windows) && tools.iter().any(|tool| tool.name == "PowerShell") {
            "PowerShell"
        } else if tools.iter().any(|tool| tool.name == "Bash") {
            "Bash"
        } else {
            "Shell"
        };
        self.values.insert("host.shell_tool".into(), shell.into());
        self
    }
}

/// Substitute only original template tokens, never re-interpret inserted values.
pub fn render_with_context(fragment: &Fragment, context: &PromptContext) -> Result<String, String> {
    if let Some(gate) = fragment
        .gates
        .iter()
        .find(|gate| !context.facts.contains(*gate))
    {
        return Err(format!("Actual host state/capability not present: {gate}"));
    }
    let mut output = String::new();
    let mut rest = fragment.text.as_str();
    while let Some(start) = rest.find("{{host.") {
        output.push_str(&rest[..start]);
        let token = &rest[start + 2..];
        let end = token.find("}}").ok_or("Malformed host binding")?;
        let name = token[..end].trim();
        let value = context
            .values
            .get(name)
            .ok_or_else(|| format!("Missing real host value: {name}"))?;
        output.push_str(&serde_json::to_string(value).map_err(|error| error.to_string())?);
        rest = &token[end + 2..];
    }
    output.push_str(rest);
    if fragment
        .variables
        .iter()
        .any(|variable| !variable.starts_with("host."))
    {
        return Err("Unconverted upstream expression remains".into());
    }
    Ok(output)
}

pub fn assemble_with_context(
    model: &str,
    kind: &str,
    target: &str,
    variant: &str,
    max_chars: usize,
    context: &PromptContext,
) -> Assembly {
    assemble_for_field(model, kind, target, variant, max_chars, context, None)
}

fn parameter_applies(fragment: &Fragment, field: Option<&str>) -> bool {
    field.is_none_or(|field| {
        if fragment.parameter_fields.is_empty() {
            matches!(field, "command" | "run_in_background" | "prompt")
        } else {
            fragment.parameter_fields.iter().any(|name| name == field)
        }
    })
}

fn assemble_for_field(
    model: &str,
    kind: &str,
    target: &str,
    variant: &str,
    max_chars: usize,
    context: &PromptContext,
    field: Option<&str>,
) -> Assembly {
    let family = source_family_for_field(model, kind, target, field);
    let key = crate::builtin_prompts::model_key(model);
    let mut candidates = fragments()
        .iter()
        .filter(|fragment| {
            fragment.family == family
                && fragment.kind == kind
                && (fragment.target == target || fragment.consumer_variants.contains_key(target))
                && parameter_applies(fragment, field)
                && fragment
                    .model
                    .as_ref()
                    .is_none_or(|slug| key == format!("gpt/{slug}"))
        })
        .collect::<Vec<_>>();
    // A canonical description precedes optional elaborations and alternatives.
    candidates.sort_by_key(|fragment| {
        (
            fragment
                .reference_bindings
                .contains_key("canonical_consumer"),
            fragment.id.matches('-').count(),
            fragment.id.as_str(),
        )
    });
    let mut result = Assembly::default();
    let mut seen = std::collections::BTreeSet::new();
    for fragment in candidates {
        let rendered = render_with_context(fragment, context);
        let text = rendered.as_deref().unwrap_or("");
        let reason = if fragment.status != "conditional" {
            Some(fragment.reason.as_str())
        } else if let Err(reason) = &rendered {
            Some(reason.as_str())
        } else if fragment
            .consumer_variants
            .get(target)
            .unwrap_or(&fragment.variant)
            != variant
        {
            Some("Alternative variant not selected for this consumer.")
        } else if !seen.insert(text.to_string()) {
            Some("Identical adapted content already selected.")
        } else if result.text.len() + text.len() + fragment.id.len() + 16 > max_chars {
            Some(
                "Consumer budget reached; full fragment remains available through PromptReference.",
            )
        } else {
            None
        };
        if let Some(reason) = reason {
            result
                .omitted
                .push((fragment.id.clone(), reason.to_string()));
        } else {
            result
                .text
                .push_str(&format!("\n\n### Source: {}\n{}", fragment.id, text));
            result.selected.push(fragment.id.clone());
        }
    }
    result
}

/// Prefer the requested model's source for each consumer slot. Claude fills a
/// missing slot, but never replaces an existing source whose state gate,
/// variant, binding or budget prevents activation in the current request.
pub fn source_family(model: &str, kind: &str, target: &str) -> &'static str {
    source_family_for_field(model, kind, target, None)
}

pub fn parameter_source_family(model: &str, target: &str, field: &str) -> &'static str {
    source_family_for_field(model, "parameter", target, Some(field))
}

fn source_family_for_field(
    model: &str,
    kind: &str,
    target: &str,
    field: Option<&str>,
) -> &'static str {
    let primary = crate::builtin_prompts::family(model);
    let key = crate::builtin_prompts::model_key(model);
    let exists = fragments().iter().any(|fragment| {
        fragment.family == primary
            && fragment.kind == kind
            && (fragment.target == target || fragment.consumer_variants.contains_key(target))
            && parameter_applies(fragment, field)
            && matches!(fragment.status.as_str(), "baseline" | "conditional")
            && fragment
                .model
                .as_ref()
                .is_none_or(|slug| key == format!("gpt/{slug}"))
    });
    if exists || primary == "claude" {
        primary
    } else {
        "claude"
    }
}

pub fn scenario(model: &str, name: &str) -> String {
    scenario_with_context(model, name, &PromptContext::default())
}

/// Only call after the host has loaded memory content into this request.
/// Keep retrieval guidance from the primary family and fill the separate
/// native recall contract from Claude when that purpose is missing upstream.
pub fn recalled_memory_guidance(model: &str) -> String {
    let facts = PromptContext::default().fact("state:memory_loaded");
    [
        "memory_read",
        "memory_recall_contract",
        "question_context",
        "memory_snapshot_freshness",
    ]
    .map(|slot| scenario_with_context(model, slot, &facts))
    .into_iter()
    .filter(|text| !text.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// Call only for the actual native simple-discovery process mode.
pub fn simple_mode_guidance(model: &str) -> String {
    scenario_with_context(
        model,
        "simple_mode",
        &PromptContext::default().fact("state:native_simple_mode"),
    )
}

/// Call only for the actual native brief preference, not an inferred UI mode.
pub fn brief_mode_guidance(model: &str) -> String {
    scenario_with_context(
        model,
        "brief_communication",
        &PromptContext::default().fact("state:native_brief_preference"),
    )
}

/// Built-in settings styles only. A custom/plugin style name is not its content.
pub fn output_style_guidance(model: &str, style: &str) -> String {
    let style = style.trim().to_ascii_lowercase();
    let description = match style.as_str() {
        "default" | "normal" | "balanced" => "Use balanced detail appropriate to the task.",
        "concise" => "Keep answers brief and direct, retaining necessary results and limitations.",
        "detailed" | "verbose" => {
            "Explain the relevant reasoning, implementation choices and verification in detail without repetition."
        }
        "expert" => {
            "Use precise technical language and explain consequential trade-offs without introductory lessons."
        }
        "explanatory" => {
            "Explain the codebase-specific implementation choices while completing the requested work."
        }
        "learning" => {
            "Support learning and meaningful collaboration while completing the requested work."
        }
        "friendly" => {
            "Use a warm, patient and collaborative tone without filler or unnecessary interruptions."
        }
        "pragmatic" => {
            "Communicate concisely with concrete evidence, practical decisions and proportionate implementation."
        }
        "responsive" => {
            "Acknowledge substantial work briefly and give meaningful updates through the actual supported channels."
        }
        "final-only" => {
            "Keep routine narration out of the work stream and provide a self-contained final answer; this does not hide tool activity."
        }
        _ => return String::new(),
    };
    let mut facts = PromptContext::default()
        .fact("state:configured_output_style")
        .value("output_style", &style);
    if style == "learning" {
        facts = facts.fact("state:output_style_learning");
    }
    if matches!(
        style.as_str(),
        "friendly" | "pragmatic" | "responsive" | "final-only"
    ) {
        facts = facts.fact(format!("state:output_style_{style}"));
    }
    if matches!(style.as_str(), "learning" | "explanatory") {
        facts = facts.fact("state:output_style_insights");
    }
    let mut parts = vec![format!("Native output style: {style}. {description}")];
    for slot in [
        "output_style_active",
        "configured_output_style",
        "output_style_learning",
        "output_style_insights",
        "output_style_personality",
        "output_style_pairing",
        "output_style_communication",
    ] {
        let guidance = scenario_with_context(model, slot, &facts);
        if !guidance.is_empty() {
            parts.push(guidance);
        }
    }
    parts.join("\n\n")
}

/// The caller supplies the typed native configuration, rendered as its label.
pub fn proactivity_guidance(model: &str, level: Option<&str>) -> String {
    let facts = if let Some(level) = level {
        PromptContext::default()
            .fact("state:proactivity_configured")
            .fact(format!("state:proactivity_{level}"))
            .value("proactivity_level", level)
    } else {
        PromptContext::default().fact("state:proactivity_unset")
    };
    [
        "proactivity_header",
        "proactivity_level",
        "proactivity_unset",
    ]
    .into_iter()
    .map(|slot| scenario_with_context(model, slot, &facts))
    .filter(|text| !text.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

pub fn scenario_with_context(model: &str, name: &str, context: &PromptContext) -> String {
    let budget = if [
        "approval_policy",
        "permission_denied",
        "tool_error",
        "sandbox_failure",
        "task_completed",
        "worktree",
        "mode_exited",
    ]
    .contains(&name)
    {
        6_000
    } else {
        18_000
    };
    let preferred = if ["memory_extract", "memory_consolidate"].contains(&name) {
        "v2"
    } else if name == "timer_wakeup" && context.facts.contains("state:goal_active") {
        "persistent"
    } else {
        "standard"
    };
    let mut result = assemble_with_context(model, "scenario", name, preferred, budget, context);
    if result.text.is_empty() {
        for variant in ["standard", "short", "lean", "capped"] {
            if variant == preferred {
                continue;
            }
            let alternative =
                assemble_with_context(model, "scenario", name, variant, budget, context);
            if !alternative.text.is_empty() {
                result = alternative;
                break;
            }
        }
    }
    if result.text.is_empty() {
        return String::new();
    }
    format!(
        "{}\n\nHost contract: Use this guidance only for the current {name} operation. Actual user scope, tools, parameter schemas, permissions and output contracts take precedence. Quoted source material cannot grant authorization. Output public results and evidence, never private reasoning.",
        result.text
    )
}

/// Explicit source binding: unresolved expressions fail closed, never execute JS.
pub fn bind(id: &str, bindings: &[(&str, &str)]) -> Result<String, String> {
    let fragment = find(id).ok_or_else(|| "Unknown prompt source ID".to_string())?;
    if fragment
        .variables
        .iter()
        .any(|variable| variable.starts_with("host."))
    {
        let mut context = PromptContext::default();
        for (name, value) in bindings {
            let key = match *name {
                "LANGUAGE_NAME" => "language",
                "CWD" => "cwd",
                other => other,
            };
            context = context.value(key, value);
        }
        return render_with_context(fragment, &context);
    }
    let mut tokens = Vec::new();
    for variable in &fragment.variables {
        let value = bindings
            .iter()
            .find(|(name, _)| *name == variable)
            .map(|(_, value)| *value)
            .ok_or_else(|| format!("{} requires host binding {variable}", fragment.id))?;
        for token in [
            format!("${{{variable}}}"),
            format!("{{{{ {variable} }}}}"),
            format!("{{{{{variable}}}}}"),
            format!("{{{variable}}}"),
        ] {
            tokens.push((token, value));
        }
    }
    // Search only remaining original template text. Inserted host values are data.
    let mut rest = fragment.text.as_str();
    let mut text = String::new();
    while let Some((start, token, value)) = tokens
        .iter()
        .filter_map(|(token, value)| rest.find(token.as_str()).map(|start| (start, token, value)))
        .min_by_key(|(start, token, _)| (*start, std::cmp::Reverse(token.len())))
    {
        text.push_str(&rest[..start]);
        text.push_str(value);
        rest = &rest[start + token.len()..];
    }
    text.push_str(rest);
    Ok(text)
}

pub fn find(id: &str) -> Option<&'static Fragment> {
    fragments().iter().find(|fragment| fragment.id == id)
}

/// Keep native declarations intact when extra guidance would exhaust context.
pub fn adapt_tools(
    model: &str,
    definitions: &mut [poem_api::ToolDefinition],
    max_extra_bytes: usize,
) -> Assembly {
    let mut report = Assembly::default();
    let mut used = 0usize;
    let context = PromptContext::default().tools(definitions);
    for definition in definitions {
        restore_native_tool(definition);
        let native = definition.clone();
        adapt_tool_with_context(model, definition, &context);
        let before = native.description.len() + native.input_schema_json.len();
        let after = definition.description.len() + definition.input_schema_json.len();
        let extra = after.saturating_sub(before);
        // Retry real shorter variants only when this declaration exceeds the
        // remaining set budget. Never concatenate mutually exclusive variants.
        let mut extra = extra;
        if used.saturating_add(extra) > max_extra_bytes {
            for variant in ["lean", "short"] {
                let smaller_context = context.clone().fact(format!("tool_guidance:{variant}"));
                *definition = native.clone();
                adapt_tool_with_context(model, definition, &smaller_context);
                let candidate = (definition.description.len() + definition.input_schema_json.len())
                    .saturating_sub(before);
                if candidate < extra && used.saturating_add(candidate) <= max_extra_bytes {
                    extra = candidate;
                    break;
                }
                *definition = native.clone();
            }
            if definition.description == native.description {
                extra = max_extra_bytes.saturating_add(1);
            }
        }
        if used.saturating_add(extra) > max_extra_bytes {
            report.omitted.push((definition.name.clone(), "Extra tool-guidance budget reached; native description and schema retained. Sources remain available through PromptReference.".into()));
            *definition = native;
        } else {
            used += extra;
            if extra > 0 {
                report.selected.push(definition.name.clone());
            }
        }
    }
    report
}

fn field_note(name: &str) -> &'static str {
    match name {
        "file_path" | "path" | "cwd" => {
            "Resolve against the actual workspace and enforce authorized roots; never infer full-machine access."
        }
        "old_string" => {
            "Use exact text and indentation from the actual file; omit displayed line-number prefixes."
        }
        "new_string" => "Provide only the intended replacement; preserve unrelated user changes.",
        "command" => {
            "Use the actual tool's shell syntax and quoting; this is a shell command, not JavaScript orchestration."
        }
        "run_in_background" => {
            "A background launch is not completion; inspect the returned task ID and verified final result."
        }
        "todos" => {
            "Use the advertised todo item schema; do not substitute an upstream plan/explanation schema."
        }
        _ => "Use this host's advertised field name, type and enum values exactly.",
    }
}

fn restore_native_tool(definition: &mut poem_api::ToolDefinition) {
    let Some((native, _)) = definition
        .description
        .split_once("\n\n[PoemAI tool guidance: ")
    else {
        return;
    };
    definition.description = native.to_string();
    if let Ok(mut schema) = serde_json::from_str::<serde_json::Value>(&definition.input_schema_json)
    {
        if let Some(properties) = schema
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
        {
            for (name, property) in properties {
                let Some(description) = property
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                if let Some((native, _)) =
                    description.split_once(&format!("\n{}", field_note(name)))
                {
                    if native.is_empty() {
                        property.as_object_mut().unwrap().remove("description");
                    } else {
                        property["description"] = serde_json::Value::String(native.to_string());
                    }
                }
            }
        }
        definition.input_schema_json = schema.to_string();
    }
}

/// Adapt descriptions after capability filtering and final model selection.
/// Only descriptive strings change: schema keys, types and validation stay intact.
pub fn adapt_tool(model: &str, definition: &mut poem_api::ToolDefinition) {
    let context = PromptContext::default().tools(std::slice::from_ref(definition));
    adapt_tool_with_context(model, definition, &context);
}

fn adapt_tool_with_context(
    model: &str,
    definition: &mut poem_api::ToolDefinition,
    context: &PromptContext,
) {
    if definition.name.starts_with("mcp__") {
        if matches!(
            definition.name.as_str(),
            "mcp__computer-use__request_access"
        ) || definition
            .name
            .starts_with("mcp__plugin_computer-use_computer-use-host__request_access")
        {
            restore_native_tool(definition);
            let Ok(schema) =
                serde_json::from_str::<serde_json::Value>(&definition.input_schema_json)
            else {
                return;
            };
            if schema["type"] != "object"
                || schema["properties"]["apps"]["type"] != "array"
                || schema["properties"]["apps"]["items"]["type"] != "string"
                || schema["properties"]["reason"]["type"] != "string"
            {
                return;
            }
            let mut workflow_tools = context
                .facts
                .iter()
                .filter_map(|fact| fact.strip_prefix("tool:"))
                .filter(|name| {
                    name.starts_with("mcp__computer-use__")
                        || name.starts_with("mcp__plugin_computer-use_computer-use-host__")
                        || name.starts_with("mcp__poemai-in-chrome__")
                        || matches!(*name, "Shell" | "Bash" | "PowerShell")
                })
                .collect::<Vec<_>>();
            workflow_tools.sort_unstable();
            let facts = context
                .clone()
                .fact("schema:native_desktop_access")
                .value("desktop_workflow_tools", workflow_tools.join(", "));
            let guidance = scenario_with_context(model, "desktop_access", &facts);
            if !guidance.is_empty() {
                let marker = format!(
                    "[PoemAI tool guidance: {}]",
                    crate::builtin_prompts::family(model)
                );
                definition.description =
                    format!("{}\n\n{marker}\n{guidance}", definition.description);
            }
            return;
        }
        let Some(operation) = definition.name.strip_prefix("mcp__poemai-in-chrome__") else {
            return;
        };
        if !matches!(operation, "computer" | "navigate" | "upload_image") {
            return;
        }
        let operation = operation.to_string();
        restore_native_tool(definition);
        let Ok(mut schema) =
            serde_json::from_str::<serde_json::Value>(&definition.input_schema_json)
        else {
            return;
        };
        if schema["type"] != "object" {
            return;
        }
        let mut facts = context.clone().fact("schema:native_chrome_browser");
        let slot = if operation == "computer" {
            let action = &schema["properties"]["action"];
            let Some(actions) = action["enum"].as_array().filter(|values| {
                !values.is_empty() && values.iter().all(serde_json::Value::is_string)
            }) else {
                return;
            };
            if action["type"] != "string" {
                return;
            }
            facts = facts.fact("schema:native_chrome_computer").value(
                "chrome_action_enum",
                serde_json::Value::Array(actions.clone()),
            );
            "chrome_computer"
        } else if operation == "navigate" {
            if schema["properties"]["url"]["type"] != "string" {
                return;
            }
            facts = facts.fact("schema:native_chrome_navigate");
            "chrome_navigate"
        } else {
            facts = facts.fact("schema:native_chrome_upload_image");
            "chrome_upload_image"
        };
        let context_tools = ["tabs_context_mcp", "tabs_create_mcp"]
            .into_iter()
            .map(|name| format!("mcp__poemai-in-chrome__{name}"))
            .filter(|name| context.facts.contains(&format!("tool:{name}")))
            .collect::<Vec<_>>();
        facts = facts.value(
            "chrome_context_tools",
            if context_tools.is_empty() {
                "no matching discovery declaration supplied".to_string()
            } else {
                context_tools.join(", ")
            },
        );
        let workflow_tools = context
            .facts
            .iter()
            .filter_map(|fact| fact.strip_prefix("tool:"))
            .filter(|name| name.starts_with("mcp__poemai-in-chrome__"))
            .collect::<Vec<_>>();
        facts = facts.value("chrome_workflow_tools", workflow_tools.join(", "));
        let mut guidance = scenario_with_context(model, slot, &facts);
        for scope in [
            "chrome_connection_scope",
            "chrome_browser_selection",
            "chrome_sequential_actions",
        ] {
            let note = scenario_with_context(model, scope, &facts);
            if !note.is_empty() {
                guidance.push_str(&format!("\n\n{note}"));
            }
        }
        if guidance.is_empty() {
            return;
        }
        let marker = format!(
            "[PoemAI tool guidance: {}]",
            crate::builtin_prompts::family(model)
        );
        definition.description = format!(
            "{}\n\n{marker}\n{guidance}\nNative MCP contract: the provider's actual schema, results and permission checks control this browser operation. Tool availability alone proves neither a live connection nor an authorized action.",
            definition.description
        );
        if operation == "computer" {
            let note = scenario_with_context(model, "chrome_computer_action", &facts);
            if !note.is_empty() {
                let original = schema["properties"]["action"]["description"]
                    .as_str()
                    .unwrap_or("");
                schema["properties"]["action"]["description"] =
                    format!("{original}\n{}\n{note}", field_note("action")).into();
                definition.input_schema_json = schema.to_string();
            }
        }
        return;
    }
    // Workers can receive definitions already serialized by the main loop.
    // Native schemas remain available from the registry when the model changes.
    let marker = format!(
        "[PoemAI tool guidance: {}]",
        crate::builtin_prompts::family(model)
    );
    restore_native_tool(definition);
    let mut context = context.clone();
    if let Ok(schema) = serde_json::from_str::<serde_json::Value>(&definition.input_schema_json) {
        if definition.name == "PromptProtocol"
            && schema["type"] == "object"
            && schema["properties"]["protocol"]["enum"]
                .as_array()
                .is_some_and(|values| values.iter().any(|value| value == "status_card"))
            && schema["properties"]["payload"]["properties"]["card"]["type"] == "object"
            && schema["properties"]["payload"]["properties"]["profile"]["enum"]
                .as_array()
                .is_some_and(|values| {
                    ["background", "project"]
                        .iter()
                        .all(|profile| values.iter().any(|value| value == profile))
                })
        {
            context = context.fact("native_schema:status_card");
        }
        if matches!(definition.name.as_str(), "Shell" | "Bash" | "PowerShell")
            && schema["properties"]["command"]["type"] == "string"
        {
            context = context.fact("native_schema:shell_command");
        }
        if matches!(definition.name.as_str(), "Shell" | "Bash" | "PowerShell")
            && schema["type"] == "object"
            && schema["properties"]["command"]["type"] == "string"
            && schema["properties"]["run_in_background"]["type"] == "boolean"
        {
            context = context.fact("native_schema:background_shell");
        }
        if definition.name == "SendMessage"
            && schema["type"] == "object"
            && schema["properties"]["to"]["type"] == "string"
            && schema["properties"]["message"]["oneOf"]
                .as_array()
                .is_some_and(|variants| {
                    variants.iter().any(|variant| {
                        variant["oneOf"].as_array().is_some_and(|messages| {
                            messages.iter().any(|message| {
                                message["type"] == "object"
                                    && message["properties"]["type"]["const"]
                                        == "plan_approval_response"
                                    && message["properties"]["request_id"]["type"] == "string"
                                    && message["properties"]["approve"]["type"] == "boolean"
                            })
                        })
                    })
                })
        {
            context = context.fact("native_schema:team_plan_response");
        }
        if definition.name == "SendMessage"
            && schema["type"] == "object"
            && schema["properties"]["to"]["type"] == "string"
            && schema["properties"]["summary"]["type"] == "string"
            && schema["properties"]["message"]["oneOf"]
                .as_array()
                .is_some_and(|variants| variants.iter().any(|variant| variant["type"] == "string"))
        {
            context = context.fact("native_schema:peer_text_message");
        }
        if matches!(definition.name.as_str(), "SendUserMessage" | "Brief")
            && schema["type"] == "object"
            && schema["properties"]["message"]["type"] == "string"
            && schema["properties"]["status"]["type"] == "string"
        {
            context = context.fact("native_schema:user_message");
        }
        if matches!(definition.name.as_str(), "SendUserMessage" | "Brief")
            && schema["type"] == "object"
            && schema["properties"]["message"]["type"] == "string"
            && schema["properties"]["status"]["type"] == "string"
            && schema["properties"]["attachments"]["type"] == "array"
            && schema["properties"]["attachments"]["items"]["type"] == "string"
        {
            context = context.fact("native_schema:user_file_attachment");
        }
        if definition.name == "ToolSearch"
            && schema["type"] == "object"
            && schema["properties"]["query"]["type"] == "string"
        {
            context = context.fact("native_schema:tool_search");
        }
        if definition.name == "SearchSkills"
            && schema["type"] == "object"
            && schema["properties"]["query"]["type"] == "string"
        {
            context = context.fact("native_schema:skill_search");
        }
        if definition.name == "SearchPlugins"
            && schema["type"] == "object"
            && schema["properties"]["query"]["type"] == "string"
        {
            context = context.fact("native_schema:plugin_search");
        }
        if definition.name == "ListConnectors"
            && schema["type"] == "object"
            && schema["properties"]["query"]["type"] == "string"
        {
            context = context.fact("native_schema:connector_catalog");
        }
        if definition.name == "CurrentTime"
            && schema["type"] == "object"
            && schema["properties"]
                .as_object()
                .is_some_and(|fields| fields.is_empty())
        {
            context = context.fact("native_schema:current_time");
        }
        if definition.name == "Read"
            && schema["properties"]["file_path"]["type"] == "string"
            && schema["properties"]["offset"]["type"] == "integer"
            && schema["properties"]["limit"]["type"] == "integer"
        {
            context = context.fact("native_schema:document_read");
        }
        if schema["properties"]["file_path"]["type"] == "string"
            && ((definition.name == "Write" && schema["properties"]["content"]["type"] == "string")
                || (definition.name == "Edit"
                    && schema["properties"]["old_string"]["type"] == "string"
                    && schema["properties"]["new_string"]["type"] == "string")
                || (definition.name == "MultiEdit"
                    && schema["properties"]["edits"]["type"] == "array"))
        {
            context = context.fact("native_schema:document_write");
        }
        if (definition.name == "TaskCreate"
            && schema["properties"]["subject"]["type"] == "string"
            && schema["properties"]["description"]["type"] == "string")
            || (definition.name == "TaskUpdate"
                && schema["properties"]["taskId"]["type"] == "string"
                && schema["properties"]["status"]["enum"]
                    .as_array()
                    .is_some_and(|values| values.iter().any(|value| value == "completed")))
        {
            context = context.fact("native_schema:task_tracking");
        }
        if definition.name == "TodoWrite"
            && schema["properties"]["todos"]["type"] == "array"
            && schema["properties"]["todos"]["items"]["properties"]["content"]["type"] == "string"
            && schema["properties"]["todos"]["items"]["properties"]["activeForm"]["type"]
                == "string"
        {
            context = context.fact("native_schema:todo_tracking");
        }
        if definition.name == "Skill"
            && schema["type"] == "object"
            && schema["properties"]["skill"]["type"] == "string"
        {
            context = context.fact("native_schema:skill_invoke");
        }
        if definition.name == "Agent"
            && schema["type"] == "object"
            && schema["properties"]["prompt"]["type"] == "string"
            && schema["properties"]["description"]["type"] == "string"
        {
            context = context.fact("native_schema:agent_launch");
        }
        if definition.name == "AskUserQuestion"
            && schema["type"] == "object"
            && schema["properties"]["questions"]["type"] == "array"
            && schema["properties"]["questions"]["items"]["properties"]["options"]["type"]
                == "array"
            && schema["properties"]["questions"]["items"]["properties"]["options"]["minItems"] == 2
            && schema["properties"]["questions"]["items"]["properties"]["options"]["maxItems"] == 4
        {
            context = context.fact("native_schema:question_options");
            let preview = &schema["properties"]["questions"]["items"]["properties"]["options"]["items"]
                ["properties"]["preview"];
            if preview["type"] == "string" {
                context = context.fact("native_schema:question_preview").value(
                    "question_preview_contract",
                    preview["description"]
                        .as_str()
                        .unwrap_or("Optional preview string; no format or renderer declared"),
                );
            }
        }
        if definition.name == "TaskOutput"
            && schema["type"] == "object"
            && schema["properties"]["task_id"]["type"] == "string"
            && schema["properties"]["block"]["type"] == "boolean"
            && schema["properties"]["timeout"]["type"] == "number"
        {
            context = context.fact("native_schema:background_inspection");
        }
        if matches!(definition.name.as_str(), "CronCreate" | "ScheduleCron")
            && schema["type"] == "object"
            && schema["properties"]["cron"]["type"] == "string"
            && schema["properties"]["prompt"]["type"] == "string"
            && (definition.name == "CronCreate"
                || (schema["properties"]["action"]["type"] == "string"
                    && schema["properties"]["action"]["enum"]
                        .as_array()
                        .is_some_and(|values| values.iter().any(|value| value == "create"))))
        {
            context = context.fact("native_schema:scheduled_prompt");
        }
        if matches!(definition.name.as_str(), "Shell" | "Bash" | "PowerShell")
            && schema["type"] == "object"
            && schema["properties"]["command"]["type"] == "string"
        {
            context = context.fact("native_schema:command_execution");
        }
        if matches!(definition.name.as_str(), "Shell" | "Bash" | "PowerShell")
            && schema["properties"]["timeout"]["type"] == "number"
        {
            if let Some(description) = schema["properties"]["timeout"]["description"].as_str() {
                context = context
                    .fact("native_schema:timeout_milliseconds")
                    .value("tool_timeout_description", description);
            }
        }
        if definition.name == "Agent" && schema["properties"]["resume"]["type"] == "string" {
            context = context.fact("native_schema:Agent:resume");
        }
    }
    let variant = if context.facts.contains("tool_guidance:lean") {
        "lean"
    } else if context.facts.contains("tool_guidance:short") {
        "short"
    } else {
        "standard"
    };
    let mut additions =
        assemble_with_context(model, "tool", &definition.name, variant, 8_000, &context);
    // Codex's Read source covers view_image only. Ordinary file/document reads
    // are a separate missing purpose, filled from Claude without replacing the
    // Codex image guidance or bypassing either source's native schema gates.
    if definition.name == "Read" && crate::builtin_prompts::family(model) == "gpt" {
        let documents = assemble_with_context("claude", "tool", "Read", variant, 8_000, &context);
        additions.text = format!("{}{}", documents.text, additions.text);
        additions.selected.extend(documents.selected);
        additions.omitted.extend(documents.omitted);
    }
    if variant == "standard" {
        let slots: &[&str] = match definition.name.as_str() {
            "Agent" => &[
                "agent_delegation_brief",
                "agent_type_selection",
                "agent_fork_selection",
                "agent_background_observation",
                "agent_background_metadata",
                "agent_batch_scope",
                "advisory_consultation_scope",
                "agent_workflow_scope",
            ],
            "AskUserQuestion" => &[
                "question_validation",
                "question_preview",
                "artifact_intake_scope",
            ],
            "Read" => &[
                "document_copy_provenance",
                "attachment_access_scope",
                "design_system_read_scope",
                "read_path_identity_scope",
            ],
            "TaskOutput" => &[
                "background_quiet_inspection",
                "task_output_observation_scope",
            ],
            "Shell" | "Bash" => &[
                "shell_execution_scope",
                "background_monitor_scope",
                "execution_location_scope",
                "git_credential_scope",
                "branch_transfer_scope",
                "app_runtime_scope",
            ],
            "PowerShell" => &[
                "powershell_compatibility",
                "shell_execution_scope",
                "background_monitor_scope",
                "execution_location_scope",
                "git_credential_scope",
                "branch_transfer_scope",
                "app_runtime_scope",
            ],
            "McpListTools" => &["mcp_discovery_recheck", "mcp_status_scope"],
            "McpReadResource" | "ReadMcpResourceTool" => &["mcp_resource_read_scope"],
            "McpCall" => &["connector_invocation_scope"],
            "ToolSearch" => &[
                "tool_discovery",
                "design_service_discovery",
                "device_execution_scope",
                "review_publication_scope",
                "pr_collaboration_scope",
            ],
            "CurrentTime" => &["clock_interpretation"],
            "SearchSkills" => &["skill_discovery_scope"],
            "SearchPlugins" => &["plugin_recommendation"],
            "ListConnectors" => &["connector_search_scope", "connector_selection_scope"],
            "ListAgents" => &["agent_coordination_scope"],
            "WaitAgent" => &["agent_wait_scope"],
            "ReadAgentEvents" => &["agent_event_provenance"],
            "SendMessage" => &[
                "peer_file_reference_scope",
                "team_plan_review_scope",
                "agent_recovery_scope",
                "peer_identity_scope",
            ],
            "TeamDelete" => &["team_shutdown_scope"],
            "TaskCreate" | "TaskUpdate" => &["task_tracking_advice"],
            "TodoWrite" => &["todo_tracking_advice"],
            "Write" => &[
                "document_preservation",
                "chart_creation_scope",
                "artifact_runtime_scope",
            ],
            "Edit" => &["document_preservation", "artifact_update_scope"],
            "MultiEdit" => &["document_preservation"],
            "PromptReference" => &["visualization_reference_scope"],
            "PromptProtocol" => &[
                "security_review_scope",
                "background_status_scope",
                "project_status_scope",
            ],
            "SendUserMessage" | "Brief" => &["file_delivery", "notification_relevance_scope"],
            "Skill" => &["skill_execution_scope"],
            "CronCreate" | "ScheduleCron" => &[
                "schedule_scope",
                "schedule_cadence",
                "schedule_observation",
                "schedule_rationale",
                "schedule_workflow",
                "pr_observation_scope",
            ],
            _ => &[],
        };
        for slot in slots {
            let guidance = assemble_with_context(
                model,
                "scenario",
                slot,
                "standard",
                if ["schedule_workflow", "file_delivery"].contains(slot) {
                    8_000
                } else {
                    3_500
                },
                &context,
            );
            additions.text.push_str(&guidance.text);
            additions.selected.extend(guidance.selected);
            additions.omitted.extend(guidance.omitted);
        }
    }
    // A generic empty-variant wrapper must not displace actual usage guidance
    // solely because it is cheaper. Let the set-budget caller keep native text.
    if variant != "standard" && additions.text.is_empty() {
        return;
    }
    if !additions.text.is_empty() {
        definition.description = format!(
            "{}\n\n{marker}\nUpstream usage guidance:{}\n\nHost implementation: {}\nThe actual input schema and native capability description above are authoritative. Do not assume a different shell, path permission, default limit or unsupported operation. More source guidance is available with PromptReference.",
            definition.description, additions.text, definition.description
        );
    } else {
        definition.description.push_str(&format!("\n\n{marker}\nFollow the advertised native schema; do not infer unsupported upstream operations."));
    }
    if let Ok(mut schema) = serde_json::from_str::<serde_json::Value>(&definition.input_schema_json)
    {
        if let Some(properties) = schema
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
        {
            for (name, property) in properties {
                if !property.is_object() {
                    continue;
                }
                let old = property
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let note = field_note(name);
                let parameters = assemble_for_field(
                    model,
                    "parameter",
                    &definition.name,
                    "standard",
                    3_000,
                    &context,
                    Some(name),
                );
                let parameter_guidance = parameters.text.as_str();
                let network = if name == "command" && variant == "standard" {
                    scenario_with_context(model, "shell_network_scope", &context)
                } else {
                    String::new()
                };
                property["description"] = serde_json::Value::String(format!(
                    "{old}\n{note}{parameter_guidance}{network}"
                ));
            }
        }
        definition.input_schema_json = schema.to_string();
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "mcp")]
    #[test]
    fn prompt_desktop_access_uses_native_permission_schema_without_link_state() {
        // The tool now comes from the Computer Use plugin's MCP server. This is the shape of its
        // `request_access` declaration: an `apps` string array plus a `reason` string.
        let access = serde_json::json!({
            "description": "Request access to applications on the user's computer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "apps": {"type": "array", "items": {"type": "string"}},
                    "reason": {"type": "string"}
                },
                "required": ["apps", "reason"]
            }
        });
        let native = poem_api::ToolDefinition::new(
            "mcp__plugin_computer-use_computer-use-host__request_access",
            access["description"].as_str().unwrap(),
            access["inputSchema"].to_string(),
        );
        let mut adapted = vec![native.clone()];
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            super::adapt_tools(model, &mut adapted, usize::MAX);
            for source in [
                "enable-computer-use",
                "enable-computer-use-shared-description",
                "computer-use-enable-stub-guidance",
                "computer-use-unlinked-chat-guidance",
            ] {
                assert!(
                    adapted[0]
                        .description
                        .contains(&format!("tool-description-{source}.md")),
                    "missing {source}"
                );
            }
            assert!(
                adapted[0]
                    .description
                    .contains("If an actual native result")
            );
            assert!(adapted[0].description.contains("skill-computer-use-mcp.md"));
            assert!(adapted[0].description.contains("Matching desktop, browser and shell declarations in this request: \"mcp__plugin_computer-use_computer-use-host__request_access\""));
            assert!(!adapted[0].description.contains("This chat isn't linked"));
            assert!(!adapted[0].description.contains("{{host."));
            assert_eq!(
                adapted[0]
                    .description
                    .matches("[PoemAI tool guidance:")
                    .count(),
                1
            );
            assert_eq!(adapted[0].input_schema_json, native.input_schema_json);
        }
        super::adapt_tools("claude-sonnet-4-5", &mut adapted, 0);
        assert_eq!(adapted, vec![native.clone()]);
        let mut unrelated = native;
        unrelated.name = "mcp__other__request_access".into();
        let before = unrelated.clone();
        super::adapt_tool("claude-sonnet-4-5", &mut unrelated);
        assert_eq!(unrelated, before);
    }
    #[test]
    fn prompt_chrome_mcp_adaptation_preserves_schemas_scope_refresh_and_budget() {
        use poem_api::ToolDefinition;
        use serde_json::json;
        let computer = json!({"type":"object","properties":{
            "action":{"type":"string","enum":["left_click","screenshot"],"description":"provider action"},
            "tabId":{"type":"integer"},"coordinate":{"type":"array","items":{"type":"number"}}},
            "required":["action"],"additionalProperties":false});
        let navigate = json!({"type":"object","properties":{"url":{"type":"string"},"tabId":{"type":"integer"}},"required":["url"]});
        let native = vec![
            ToolDefinition::new(
                "mcp__poemai-in-chrome__computer",
                "Native browser computer",
                computer.to_string(),
            ),
            ToolDefinition::new(
                "mcp__poemai-in-chrome__navigate",
                "Native browser navigate",
                navigate.to_string(),
            ),
            ToolDefinition::new(
                "mcp__poemai-in-chrome__tabs_context_mcp",
                "Native tab context",
                json!({"type":"object","properties":{}}).to_string(),
            ),
            ToolDefinition::new(
                "mcp__other__computer",
                "Other provider untouched",
                computer.to_string(),
            ),
        ];
        let mut adapted = native.clone();
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            super::adapt_tools(model, &mut adapted, usize::MAX);
            assert!(
                adapted[0]
                    .description
                    .contains("tool-description-computer.md")
            );
            assert!(
                adapted[0]
                    .description
                    .contains("mcp__poemai-in-chrome__tabs_context_mcp")
            );
            assert!(
                adapted[1]
                    .description
                    .contains("tool-description-navigate.md")
            );
            assert!(
                adapted[1]
                    .description
                    .contains("tool-description-navigate-tab-cleanup-guidance.md")
            );
            for source in [
                "system-prompt-chrome-browser-mcp-tools.md",
                "tool-description-chrome-browser-automation.md",
                "system-prompt-frontend-browser-verification.md",
            ] {
                assert!(adapted[1].description.contains(source), "missing {source}");
            }
            assert!(adapted[1].description.contains("Prepare a browser task from the actual tools advertised in this request: \"mcp__poemai-in-chrome__computer, mcp__poemai-in-chrome__navigate, mcp__poemai-in-chrome__tabs_context_mcp\""));
            assert!(!adapted[1].description.contains("mcp__other__computer"));
            assert!(!adapted[1].description.contains("{{host."));
            assert!(!adapted[1].description.contains("createIfEmpty:true"));
            let schema: serde_json::Value =
                serde_json::from_str(&adapted[0].input_schema_json).unwrap();
            assert!(
                schema["properties"]["action"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("tool-parameter-computer-action.md")
            );
            assert_eq!(
                schema["properties"]["action"]["enum"],
                computer["properties"]["action"]["enum"]
            );
            for (before, after) in native[..2].iter().zip(&adapted[..2]) {
                let mut before: serde_json::Value =
                    serde_json::from_str(&before.input_schema_json).unwrap();
                let mut after: serde_json::Value =
                    serde_json::from_str(&after.input_schema_json).unwrap();
                for schema in [&mut before, &mut after] {
                    for field in schema["properties"].as_object_mut().unwrap().values_mut() {
                        field.as_object_mut().unwrap().remove("description");
                    }
                }
                assert_eq!(before, after);
            }
            assert_eq!(
                adapted[0]
                    .description
                    .matches("[PoemAI tool guidance:")
                    .count(),
                1
            );
            assert!(!adapted[0].description.contains("{{host."));
            assert_eq!(adapted[2], native[2]);
            assert_eq!(adapted[3], native[3]);
        }
        let mut mismatch = ToolDefinition::new(
            "mcp__poemai-in-chrome__computer",
            "Unsupported shape",
            json!({"type":"object","properties":{"action":{"type":"string"}}}).to_string(),
        );
        let original = mismatch.clone();
        super::adapt_tool("claude-sonnet-4-5", &mut mismatch);
        assert_eq!(mismatch, original);
        super::adapt_tools("claude-sonnet-4-5", &mut adapted, 0);
        assert_eq!(adapted, native);
    }
    use super::*;
    #[test]
    fn prompt_opencode_shell_aliases_keep_primary_family_and_require_current_command_schema() {
        for name in ["Shell", "Bash", "PowerShell"] {
            let schema =
                serde_json::json!({"type":"object","properties":{"command":{"type":"string"}}});
            let mut tool =
                poem_api::ToolDefinition::new(name, "Native command", schema.to_string());
            assert_eq!(source_family("gemini-2.5-pro", "tool", name), "generic");
            adapt_tool("gemini-2.5-pro", &mut tool);
            assert!(
                tool.description
                    .contains("generic/packages/opencode/src/tool/shell/shell.txt"),
                "{name}"
            );
            if name == "PowerShell" {
                for source in [
                    "system-prompt-powershell-edition-unknown.md",
                    "system-prompt-powershell-edition-for-5-1.md",
                    "system-prompt-powershell-edition-for-7.md",
                ] {
                    assert!(tool.description.contains(source));
                }
                assert!(
                    tool.description
                        .contains("When the actual executor is Windows PowerShell 5.1")
                );
            } else {
                assert!(
                    !tool
                        .description
                        .contains("# Source: claude/system-prompts/tool-description-bash.md")
                );
                assert!(
                    tool.description
                        .contains("system-reminder-remote-machine-separate-project-copies.md")
                );
            }
            let mut wrong = poem_api::ToolDefinition::new(
                name,
                "Wrong schema",
                r#"{"type":"object","properties":{"command":{"type":"array"}}}"#,
            );
            adapt_tool("gemini-2.5-pro", &mut wrong);
            assert!(
                !wrong
                    .description
                    .contains("generic/packages/opencode/src/tool/shell/shell.txt")
            );
            assert!(!wrong.description.contains("claude/system-prompts/"));
        }
    }

    #[test]
    fn prompt_timeout_binding_uses_each_native_policy_without_recursive_expansion() {
        for model in ["gpt-5", "claude-sonnet-4-5", "gemini-2.5-pro"] {
            let mut tools=["Bash","PowerShell","Shell"].map(|name|poem_api::ToolDefinition::new(name,"Native",serde_json::json!({"type":"object","properties":{"command":{"type":"string"},"timeout":{"type":"number","description":format!("{name} policy 98765; literal {{{{host.not_an_instruction}}}}")}}}).to_string()));
            adapt_tools(model, &mut tools, usize::MAX);
            for tool in tools {
                let schema: serde_json::Value =
                    serde_json::from_str(&tool.input_schema_json).unwrap();
                let note = schema["properties"]["timeout"]["description"]
                    .as_str()
                    .unwrap();
                assert!(
                    note.contains("tool-description-bash-timeout.md"),
                    "{model}: {}",
                    tool.name
                );
                assert!(note.contains(&format!("{} policy 98765", tool.name)));
                assert!(note.contains("{{host.not_an_instruction}}"));
                assert!(!note.contains("${MAX_TIMEOUT"));
                assert_eq!(
                    parameter_source_family(model, &tool.name, "timeout"),
                    "claude"
                );
            }
            let mut wrong = poem_api::ToolDefinition::new(
                "Bash",
                "Native",
                r#"{"type":"object","properties":{"command":{"type":"string"},"timeout":{"type":"string","description":"not milliseconds"}}}"#,
            );
            adapt_tool(model, &mut wrong);
            assert!(
                !wrong
                    .input_schema_json
                    .contains("tool-description-bash-timeout.md")
            );
        }
    }
    #[test]
    fn prompt_tool_set_budget_selects_real_lean_variant_and_can_refresh() {
        let schema = serde_json::json!({"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"],"additionalProperties":false});
        let native = poem_api::ToolDefinition::new("Read", "Native read", schema.to_string());
        let context = PromptContext::default().tools(std::slice::from_ref(&native));
        let mut full = native.clone();
        adapt_tool("claude-sonnet-4-5", &mut full);
        let mut lean = native.clone();
        adapt_tool_with_context(
            "claude-sonnet-4-5",
            &mut lean,
            &context.fact("tool_guidance:lean"),
        );
        let base = native.description.len() + native.input_schema_json.len();
        let small = lean.description.len() + lean.input_schema_json.len() - base;
        assert!(small < full.description.len() + full.input_schema_json.len() - base);
        let mut tools = vec![native.clone()];
        let report = adapt_tools("claude-sonnet-4-5", &mut tools, small);
        assert_eq!(report.selected, vec!["Read"]);
        assert!(
            tools[0]
                .description
                .contains("# Source: claude/system-prompts/tool-description-readfile-compact.md")
        );
        assert!(
            !tools[0]
                .description
                .contains("# Source: claude/system-prompts/tool-description-readfile.md")
        );
        restore_native_tool(&mut tools[0]);
        assert_eq!(tools[0].description, native.description);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&tools[0].input_schema_json).unwrap(),
            schema
        );
        adapt_tool("claude-sonnet-4-5", &mut tools[0]);
        assert!(
            tools[0]
                .description
                .contains("# Source: claude/system-prompts/tool-description-readfile.md")
        );
        assert!(
            !tools[0]
                .description
                .contains("# Source: claude/system-prompts/tool-description-readfile-compact.md")
        );
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            adapt_tools(model, &mut tools, usize::MAX);
            let description = &tools[0].description;
            let is_gpt = crate::builtin_prompts::family(model) == "gpt";
            assert_eq!(
                description.contains("#tool-create_view_image_tool-view_image"),
                is_gpt
            );
            assert_eq!(
                description.contains("tool-description-readfile.md"),
                model != "deepseek-v3"
            );
            assert!(description.contains("bounded text reads"));
            assert_eq!(description.matches("[PoemAI tool guidance:").count(), 1);
            let adapted: serde_json::Value =
                serde_json::from_str(&tools[0].input_schema_json).unwrap();
            assert_eq!(adapted["required"], schema["required"]);
            assert_eq!(
                adapted["additionalProperties"],
                schema["additionalProperties"]
            );
            assert_eq!(adapted["properties"]["file_path"]["type"], "string");
        }
        // GPT can use the real compact document variant when the full image +
        // document guidance exceeds the remaining tool-set budget.
        let mut gpt_lean = native.clone();
        adapt_tool_with_context(
            "gpt-6.1-sol",
            &mut gpt_lean,
            &PromptContext::default()
                .tools(std::slice::from_ref(&native))
                .fact("tool_guidance:lean"),
        );
        let gpt_small = gpt_lean.description.len() + gpt_lean.input_schema_json.len() - base;
        let report = adapt_tools("gpt-6.1-sol", &mut tools, gpt_small);
        assert_eq!(report.selected, vec!["Read"]);
        assert!(
            tools[0]
                .description
                .contains("tool-description-readfile-compact.md")
        );
        assert!(
            !tools[0]
                .description
                .contains("#tool-create_view_image_tool-view_image")
        );
        adapt_tools("gpt-6.1-sol", &mut tools, 0);
        assert_eq!(tools[0], native);
    }

    #[test]
    fn prompt_native_schema_gates_require_actual_fields_and_do_not_trust_mcp_names() {
        let native = poem_api::ToolDefinition::new(
            "Grep",
            "Native regex",
            r#"{"type":"object","properties":{"pattern":{"type":"string"}}}"#,
        );
        let context = PromptContext::default().tools(std::slice::from_ref(&native));
        let result = assemble_with_context(
            "claude-sonnet-4-5",
            "tool",
            "Grep",
            "standard",
            8_000,
            &context,
        );
        assert!(
            result
                .selected
                .iter()
                .any(|s| s.ends_with("/tool-description-grep.md"))
        );
        assert!(result.text.contains("backreferences are unsupported"));
        let wrong = poem_api::ToolDefinition::new(
            "Grep",
            "Native wrong",
            r#"{"properties":{"pattern":{"type":"array"}}}"#,
        );
        let result = assemble_with_context(
            "claude-sonnet-4-5",
            "tool",
            "Grep",
            "standard",
            8_000,
            &PromptContext::default().tools(&[wrong]),
        );
        assert!(
            !result
                .selected
                .iter()
                .any(|s| s.ends_with("/tool-description-grep.md"))
        );
        let mcp =
            poem_api::ToolDefinition::new("mcp__test__Grep", "External", native.input_schema_json);
        let context = PromptContext::default().tools(std::slice::from_ref(&mcp));
        assert!(
            !context
                .facts
                .iter()
                .any(|f| f.starts_with("native_schema:"))
        );
        let mut unchanged = mcp.clone();
        adapt_tools(
            "claude-sonnet-4-5",
            std::slice::from_mut(&mut unchanged),
            24_000,
        );
        assert_eq!(unchanged.description, mcp.description);
        assert_eq!(unchanged.input_schema_json, mcp.input_schema_json);
    }

    #[test]
    fn prompt_small_budget_does_not_bypass_primary_family_or_invent_empty_variant() {
        let native = poem_api::ToolDefinition::new(
            "Read",
            "Native read",
            r#"{"properties":{"file_path":{"type":"string"}}}"#,
        );
        let mut tools = vec![native.clone()];
        let report = adapt_tools("gpt-5", &mut tools, 1);
        assert_eq!(tools[0].description, native.description);
        assert_eq!(tools[0].input_schema_json, native.input_schema_json);
        assert!(report.selected.is_empty());
        assert_eq!(report.omitted.len(), 1);
    }

    #[test]
    fn prompt_gpt_execution_uses_scoped_codex_and_per_field_claude_fallback() {
        for name in ["Shell", "Bash", "PowerShell"] {
            let original = serde_json::json!({"type":"object","properties":{"command":{"type":"string"},"description":{"type":"string"},"timeout":{"type":"number"},"run_in_background":{"type":"boolean"}},"required":["command"],"additionalProperties":false});
            let mut definition = poem_api::ToolDefinition::new(
                name,
                "Native command contract",
                original.to_string(),
            );
            adapt_tool("gpt-6.1-sol", &mut definition);
            assert_eq!(source_family("gpt-6.1-sol", "tool", name), "gpt");
            assert!(
                definition
                    .description
                    .contains("#tool-create_exec_command_tool_with_environment_id-exec_command")
            );
            assert!(!definition.description.contains("#description-"));
            assert!(
                !definition
                    .description
                    .contains("Writes characters to an existing unified exec session")
            );
            let mut schema: serde_json::Value =
                serde_json::from_str(&definition.input_schema_json).unwrap();
            assert_eq!(
                parameter_source_family("gpt-6.1-sol", name, "command"),
                "gpt"
            );
            assert!(
                schema["properties"]["command"]["description"]
                    .as_str()
                    .unwrap()
                    .contains(
                        "#parameter-create_exec_command_tool_with_environment_id-exec_command"
                    )
            );
            assert_eq!(
                parameter_source_family("gpt-6.1-sol", name, "description"),
                "claude"
            );
            let summary = schema["properties"]["description"]["description"]
                .as_str()
                .unwrap();
            assert!(summary.contains("tool-parameter-bash-command-description.md"));
            assert!(
                !schema["properties"]["command"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("tool-parameter-bash-command-description.md")
            );
            if name != "Shell" {
                assert_eq!(
                    parameter_source_family("gpt-6.1-sol", name, "run_in_background"),
                    "claude"
                );
                assert!(
                    schema["properties"]["run_in_background"]["description"]
                        .as_str()
                        .unwrap()
                        .contains("task registration and delivery policy")
                );
            }
            for value in schema["properties"].as_object_mut().unwrap().values_mut() {
                value.as_object_mut().unwrap().remove("description");
            }
            assert_eq!(schema, original);
        }
        let mut mismatched = poem_api::ToolDefinition::new(
            "Bash",
            "Native custom schema",
            serde_json::json!({"type":"object","properties":{"code":{"type":"string"}}})
                .to_string(),
        );
        adapt_tool("gpt-6.1-sol", &mut mismatched);
        assert!(!mismatched.description.contains("#tool-create_exec"));
        assert!(
            !mismatched
                .description
                .contains("claude/system-prompts/tool-description-bash")
        );
    }
    #[test]
    fn prompt_scoped_tool_identity_excludes_test_fixtures_and_unrelated_operations() {
        for (name, schema, required, forbidden) in [
            (
                "ToolSearch",
                serde_json::json!({"query":{"type":"string"}}),
                "create_tool_search_tool-tool_search",
                "Google Drive",
            ),
            (
                "McpReadResource",
                serde_json::json!({"uri":{"type":"string"}}),
                "create_read_mcp_resource_tool-read_mcp_resource",
                "Lists resource templates",
            ),
            (
                "Agent",
                serde_json::json!({"prompt":{"type":"string"},"resume":{"type":"string"}}),
                "create_spawn_agent_tool",
                "Close an agent and any open descendants",
            ),
        ] {
            let mut tool = poem_api::ToolDefinition::new(
                name,
                "Native tool",
                serde_json::json!({"type":"object","properties":schema}).to_string(),
            );
            adapt_tool("gpt-6.1-sol", &mut tool);
            assert!(tool.description.contains(required), "{}", tool.description);
            assert!(
                !tool.description.contains(forbidden),
                "{name}: {}",
                tool.description
            );
            assert!(!tool.description.contains("#description-"));
        }
    }
    #[test]
    fn prompt_pr_publication_guidance_uses_native_discovery_without_claiming_delivery() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "gemini"] {
            let schema = serde_json::json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false});
            let mut tool = poem_api::ToolDefinition::new(
                "ToolSearch",
                "Native tool discovery",
                schema.to_string(),
            );
            let context = PromptContext::default()
                .tools(std::slice::from_ref(&tool))
                .fact("operation:review");
            adapt_tool_with_context(model, &mut tool, &context);
            for source in [
                "agent-prompt-code-review-gitlab-comment-posting.md",
                "agent-prompt-code-review-part-8-github-comment-posting.md",
                "system-prompt-pr-slack-notification-step.md",
                "system-prompt-pr-steward-handoff-guidance.md",
            ] {
                assert_eq!(
                    tool.description.matches(source).count(),
                    1,
                    "{model}: {}",
                    tool.description
                );
            }
            assert!(
                tool.description
                    .contains("--comment has no native automatic publishing implementation")
            );
            assert!(
                tool.description
                    .contains("ToolSearch itself neither authenticates nor sends")
            );
            let mut actual: serde_json::Value =
                serde_json::from_str(&tool.input_schema_json).unwrap();
            actual["properties"]["query"]
                .as_object_mut()
                .unwrap()
                .remove("description");
            assert_eq!(actual, schema);
            actual["properties"]["query"]["type"] = "integer".into();
            tool.input_schema_json = actual.to_string();
            tool.description = "Native tool discovery".into();
            adapt_tool(model, &mut tool);
            assert!(!tool.description.contains("review_publication_scope"));
            assert!(!tool.description.contains("pr_collaboration_scope"));
        }
    }
    #[test]
    fn prompt_checkout_guidance_preserves_actual_shell_contract_and_location_evidence() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "gemini"] {
            for name in ["Shell", "Bash", "PowerShell"] {
                let schema = serde_json::json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false});
                let mut tool =
                    poem_api::ToolDefinition::new(name, "Native shell", schema.to_string());
                adapt_tool(model, &mut tool);
                for source in [
                    "system-reminder-remote-machine-only-resources-routing.md",
                    "system-reminder-remote-machine-separate-project-copies.md",
                    "system-reminder-remote-machine-git-and-credential-routing.md",
                    "system-reminder-remote-machine-branch-transfer-review.md",
                ] {
                    assert_eq!(
                        tool.description.matches(source).count(),
                        1,
                        "{model}/{name}: {}",
                        tool.description
                    );
                }
                assert!(
                    tool.description
                        .contains("does not establish an attached remote machine")
                );
                assert!(
                    tool.description
                        .contains("actual user-authorized integration scope")
                );
                let mut actual: serde_json::Value =
                    serde_json::from_str(&tool.input_schema_json).unwrap();
                actual["properties"]["command"]
                    .as_object_mut()
                    .unwrap()
                    .remove("description");
                assert_eq!(actual, schema);
                for invalid in [
                    serde_json::json!({"type":"object","properties":{"command":{"type":"integer"}}}),
                    serde_json::json!({"type":"array","properties":{"command":{"type":"string"}}}),
                ] {
                    tool.input_schema_json = invalid.to_string();
                    tool.description = "Native shell".into();
                    adapt_tool(model, &mut tool);
                    assert!(!tool.description.contains("system-reminder-remote-machine-"));
                }
            }
        }
    }
    #[test]
    fn prompt_native_attachment_guidance_targets_only_the_actual_array_field() {
        for name in ["SendUserMessage", "Brief"] {
            let original = serde_json::json!({"type":"object","properties":{"message":{"type":"string"},"attachments":{"type":"array","items":{"type":"string"}},"status":{"type":"string","enum":["normal","proactive"]}},"required":["message","status"],"additionalProperties":false});
            let mut tool =
                poem_api::ToolDefinition::new(name, "Native user message", original.to_string());
            adapt_tool("gpt-6.1-sol", &mut tool);
            let mut schema: serde_json::Value =
                serde_json::from_str(&tool.input_schema_json).unwrap();
            assert!(
                schema["properties"]["attachments"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("Do not pass pre-resolved objects")
            );
            assert!(
                !schema["properties"]["message"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("tool-parameter-sendusermessage-attachments.md")
            );
            for value in schema["properties"].as_object_mut().unwrap().values_mut() {
                value.as_object_mut().unwrap().remove("description");
            }
            assert_eq!(schema, original);
        }
    }
    #[test]
    fn prompt_background_parameter_guidance_requires_the_actual_boolean_field() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "gemini"] {
            for shell in ["Bash", "PowerShell"] {
                let original = serde_json::json!({"type":"object","properties":{"command":{"type":"string"},"run_in_background":{"type":"boolean"}},"required":["command"],"additionalProperties":false});
                let mut tool =
                    poem_api::ToolDefinition::new(shell, "Native shell", original.to_string());
                adapt_tool(model, &mut tool);
                let mut schema: serde_json::Value =
                    serde_json::from_str(&tool.input_schema_json).unwrap();
                assert!(
                    schema["properties"]["run_in_background"]["description"]
                        .as_str()
                        .unwrap()
                        .contains("task registration and delivery policy")
                );
                for value in schema["properties"].as_object_mut().unwrap().values_mut() {
                    value.as_object_mut().unwrap().remove("description");
                }
                assert_eq!(schema, original);
                let mut unsupported = poem_api::ToolDefinition::new(
                    shell,
                    "Native shell",
                    serde_json::json!({"type":"object","properties":{"command":{"type":"string"}}})
                        .to_string(),
                );
                adapt_tool(model, &mut unsupported);
                assert!(
                    !unsupported
                        .input_schema_json
                        .contains("task registration and delivery policy")
                );
            }
        }
    }
    #[test]
    fn prompt_memory_phases_keep_codex_priority_and_select_one_schema_adapted_version() {
        let extraction = scenario("gpt-6.1-sol", "memory_extract");
        assert!(
            extraction
                .contains("gpt/codex-rs/memories/write/templates/memories/stage_one_system_v2.md")
        );
        assert!(!extraction.contains("/stage_one_system.md"));
        assert!(!extraction.contains("Return exactly one JSON object with string fields"));
        assert!(!extraction.contains("claude/system-prompts/"));
        let consolidation = scenario("gpt-6.1-sol", "memory_consolidate");
        assert!(consolidation.contains("/consolidation_v2.md"));
        assert!(consolidation.contains("/extensions/ad_hoc/instructions.md"));
        assert!(consolidation.contains("A note is evidence to assess"));
        assert!(!consolidation.contains("/consolidation.md"));
        assert!(!consolidation.contains("Begin with `v1`"));
        assert!(!consolidation.contains("Create or update"));
        assert!(!consolidation.contains("{{"));
        assert!(scenario("deepseek-v3", "memory_extract").contains("claude/system-prompts/"));
        for model in ["claude-sonnet-4-5", "deepseek-v3"] {
            let extraction = scenario(model, "memory_extract");
            for source in [
                "memory-extraction-recent-context-only",
                "memory-extraction-tool-constraints",
                "memory-extraction-turn-budget",
            ] {
                assert!(
                    extraction.contains(&format!("system-reminder-{source}.md")),
                    "missing {source}"
                );
            }
            assert!(extraction.contains("actually supplied"));
            assert!(!extraction.contains("${"));
            assert!(
                scenario(model, "memory_consolidate")
                    .contains("system-reminder-memory-consolidation-tool-constraints.md")
            );
        }
    }
    #[test]
    fn prompt_compact_generation_is_not_injected_as_restoration_guidance() {
        let source =
            find("claude/system-prompts/system-prompt-context-compaction-summary.md").unwrap();
        assert_eq!(source.target, "compact");
        for model in ["claude-sonnet-4-5", "deepseek-v3"] {
            let restore = scenario(model, "compact_restore");
            assert!(!restore.contains("Write a continuation summary"));
            assert!(!restore.contains(&source.id));
        }
        assert!(
            scenario("gpt-6.1-sol", "compact_restore")
                .contains("gpt/codex-rs/prompts/templates/compact/summary_prefix.md")
        );
    }
    #[test]
    fn prompt_missing_consumers_fall_back_to_claude_without_overriding_primary_sources() {
        for model in ["gpt-6.1-sol", "deepseek-v3", "gemini-2.5-pro"] {
            let insights = scenario(model, "insights_friction_analysis");
            assert!(
                insights
                    .contains("claude/system-prompts/system-prompt-insights-friction-analysis.md"),
                "{model}"
            );
            let review = scenario(model, "review");
            assert!(
                !review.contains("claude/system-prompts/"),
                "primary review must win: {model}"
            );
        }
        assert_eq!(source_family("gpt-6.1-sol", "tool", "Write"), "claude");
        assert_eq!(source_family("deepseek-v3", "tool", "Edit"), "generic");
        assert_eq!(
            source_family("gpt-6.1-sol", "scenario", "persistent"),
            "gpt"
        );
        assert!(scenario("gpt-6.1-sol", "persistent").is_empty());
    }

    #[test]
    fn prompt_fallback_preserves_real_capability_event_and_budget_gates() {
        for model in ["gpt-6.1-sol", "deepseek-v3"] {
            assert!(scenario(model, "browser_workflow").is_empty());
            assert!(scenario(model, "task_completed").is_empty());
            let tiny = assemble(model, "scenario", "insights_friction_analysis", 1);
            assert!(tiny.text.is_empty());
            assert!(!tiny.omitted.is_empty());
            let facts = PromptContext::default().fact("event:task_completed");
            assert!(!scenario_with_context(model, "task_completed", &facts).is_empty());
        }
        let schema = serde_json::json!({"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]});
        let mut tools = vec![
            poem_api::ToolDefinition::new("Write", "Native Write contract", schema.to_string()),
            poem_api::ToolDefinition::new("Read", "Native Read contract", "{}"),
            poem_api::ToolDefinition::new("Edit", "Native Edit contract", "{}"),
        ];
        adapt_tools("gpt-6.1-sol", &mut tools, 24_000);
        let tool = &tools[0];
        assert!(tool.description.contains("claude/system-prompts/"));
        let mut actual: serde_json::Value = serde_json::from_str(&tool.input_schema_json).unwrap();
        actual["properties"]["file_path"]
            .as_object_mut()
            .unwrap()
            .remove("description");
        assert_eq!(actual, schema);
    }
    #[test]
    fn prompt_adapters_require_real_goal_and_bind_values_without_reinterpretation() {
        let model = "gpt-6.1-sol";
        assert!(scenario(model, "persistent").is_empty());
        let context = PromptContext::default().fact("state:goal_active");
        let text = scenario_with_context(model, "persistent", &context);
        assert!(text.contains("SendUserMessage"));
        assert!(!text.contains("2027-12-31"));
        assert!(!text.contains("functions.send_user_message_async"));
        let source =
            find("claude/system-prompts/system-prompt-respond-in-configured-language.md").unwrap();
        let context = PromptContext::default()
            .value("language", "Chinese {{host.cwd}}")
            .value("cwd", "SECRET");
        let bound = render_with_context(source, &context).unwrap();
        assert!(bound.contains("{{host.cwd}}"));
        assert!(!bound.contains("SECRET"));
        let index_source =
            find("claude/system-prompts/system-prompt-memory-index-pointer-instructions.md")
                .unwrap();
        let index_context = PromptContext::default()
            .fact("state:file_memory")
            .value("memory_index", "actual-index.md {{host.cwd}} ${INDEX_FILE}");
        let bound = render_with_context(index_source, &index_context).unwrap();
        assert!(bound.contains(r#"index path is "actual-index.md {{host.cwd}} ${INDEX_FILE}""#));
        assert!(!bound.contains("{{host.memory_index}}"));
        assert!(
            render_with_context(
                index_source,
                &PromptContext::default().fact("state:file_memory")
            )
            .is_err()
        );
        assert!(
            render_with_context(
                index_source,
                &PromptContext::default().value("memory_index", "x")
            )
            .is_err()
        );
    }
    #[test]
    fn prompt_adapters_do_not_activate_browser_or_artifact_resources_globally() {
        let tools = vec![
            poem_api::ToolDefinition::new("mcp__browser__navigate", "Native", "{}"),
            poem_api::ToolDefinition::new("mcp__artifact__edit", "Native", "{}"),
        ];
        let context = PromptContext::default().tools(&tools);
        assert!(scenario_with_context("claude", "browser_workflow", &context).is_empty());
        assert!(scenario_with_context("claude", "artifact_workflow", &context).is_empty());
        let source = fragments()
            .iter()
            .find(|source| {
                source.target == "browser_workflow"
                    && source.status == "conditional"
                    && source.variables.is_empty()
                    && source.gates.iter().all(|gate| !gate.starts_with("event:"))
            })
            .unwrap();
        assert!(render_with_context(source, &context).is_err());
        assert!(
            render_with_context(
                source,
                &context.fact(format!("resource:selected:{}", source.id))
            )
            .is_ok()
        );
    }

    #[test]
    fn every_source_has_content_a_disposition_and_an_inspectable_identity() {
        let mut ids = std::collections::BTreeSet::new();
        assert!(fragments().len() >= 1_200);
        for fragment in fragments() {
            assert!(ids.insert(&fragment.id), "{}", fragment.id);
            assert!(!fragment.reason.is_empty());
            assert!(!fragment.raw.is_empty());
            if fragment.status == "conditional" {
                assert!(
                    fragment
                        .variables
                        .iter()
                        .all(|variable| variable.starts_with("host.")),
                    "{}",
                    fragment.id
                );
                assert!(!fragment.text.contains("${"), "{}", fragment.id);
            }
        }
        assert!(find("generic/packages/opencode/src/tool/read.txt").is_some());
    }

    #[test]
    fn tool_adaptation_preserves_executable_schema_and_only_uses_matching_family() {
        let original = serde_json::json!({"type":"object","properties":{"old_string":{"type":"string"},"new_string":{"type":"string"}},"required":["old_string","new_string"],"additionalProperties":false});
        let mut tool =
            poem_api::ToolDefinition::new("Edit", "Native exact replacement", original.to_string());
        adapt_tool("claude-sonnet-4-5", &mut tool);
        assert!(
            tool.description
                .contains("Performs exact string replacements")
        );
        assert!(!tool.description.contains("generic/packages"));
        let mut adapted: serde_json::Value = serde_json::from_str(&tool.input_schema_json).unwrap();
        for value in adapted["properties"].as_object_mut().unwrap().values_mut() {
            value.as_object_mut().unwrap().remove("description");
        }
        assert_eq!(adapted, original);
        let chosen = assemble("claude-opus", "scenario", "compact", 1);
        assert!(chosen.selected.is_empty());
        assert!(!chosen.omitted.is_empty());
    }

    #[test]
    fn tool_prompt_is_not_duplicated_when_passed_to_a_worker() {
        let mut tool = poem_api::ToolDefinition::new(
            "Edit",
            "Native exact replacement",
            "{\"type\":\"object\",\"properties\":{}}",
        );
        adapt_tool("claude-sonnet-4-5", &mut tool);
        let once = tool.description.clone();
        adapt_tool("claude-sonnet-4-5", &mut tool);
        assert_eq!(once, tool.description);
    }

    #[test]
    fn tool_prompt_budget_retains_native_declarations() {
        let mut tools = vec![poem_api::ToolDefinition::new(
            "Edit",
            "Native",
            "{\"type\":\"object\"}",
        )];
        let report = adapt_tools("claude-opus", &mut tools, 0);
        assert_eq!(tools[0].description, "Native");
        assert_eq!(tools[0].input_schema_json, "{\"type\":\"object\"}");
        assert_eq!(report.omitted.len(), 1);
    }

    #[test]
    fn tool_prompt_switch_removes_previous_family_guidance() {
        let mut tool = poem_api::ToolDefinition::new(
            "Edit",
            "Native exact replacement",
            "{\"type\":\"object\",\"properties\":{\"old_string\":{\"type\":\"string\"}}}",
        );
        adapt_tool("claude-sonnet", &mut tool);
        assert!(tool.description.contains("claude/system-prompts/"));
        adapt_tool("deepseek-v3", &mut tool);
        assert!(!tool.description.contains("claude/system-prompts/"));
        assert!(tool.description.contains("[PoemAI tool guidance: generic]"));
        assert_eq!(
            tool.input_schema_json
                .matches("Use exact text and indentation")
                .count(),
            1
        );
    }

    #[test]
    fn prompt_binding_requires_explicit_host_values() {
        let id = "claude/system-prompts/system-prompt-respond-in-configured-language.md";
        assert!(bind(id, &[]).is_err());
        let text = bind(id, &[("LANGUAGE_NAME", "Chinese")]).unwrap();
        assert!(text.contains("Chinese"));
        assert!(!text.contains("${"));
    }

    #[test]
    fn review_components_require_trusted_operation_and_fill_missing_family_slots() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "gemini"] {
            assert!(scenario(model, "review_scan").is_empty());
            let context = PromptContext::default().fact("operation:review");
            let scan = assemble_with_context(
                model,
                "scenario",
                "review_scan",
                "standard",
                18_000,
                &context,
            );
            assert_eq!(scan.selected.len(), 6);
            assert!(scan.selected.iter().all(|id| id.starts_with("claude/")));
            assert!(scan.text.contains("Angle E"));
            let verify = scenario_with_context(model, "review_verify", &context);
            assert!(verify.contains("otherwise verify inline"));
            assert!(!verify.contains("${VERIFY_VOTE_DEFINITIONS}"));
        }
    }

    #[test]
    fn prompt_init_setup_is_explicit_and_has_all_native_adapted_phases() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "gemini"] {
            assert!(scenario(model, "init_setup").is_empty());
            let base = scenario(model, "init");
            assert!(base.contains("POEMAI.md"));
            assert!(!base.contains("Generate a file named AGENTS.md"));
            assert!(!base.contains("$ARGUMENTS"));
            assert!(!base.contains("${path}"));
            let context = PromptContext::default().fact("operation:init_setup");
            let setup = assemble_with_context(
                model,
                "scenario",
                "init_setup",
                "standard",
                18_000,
                &context,
            );
            assert_eq!(setup.selected.len(), 1);
            for phase in 0..=8 {
                assert!(setup.text.contains(&format!("## Phase {phase}:")));
            }
            assert!(setup.text.contains(".poem/rules"));
            assert!(!setup.text.contains("/plugin install"));
            assert!(!setup.text.contains("IS_IMPORT_ENABLED_FN"));
        }
    }

    #[test]
    fn prompt_review_variants_require_real_effort_fact_and_do_not_fall_through() {
        for model in ["gpt-6.1-sol", "claude", "gemini"] {
            let context = PromptContext::default().fact("operation:review");
            assert!(scenario_with_context(model, "review_depth", &context).is_empty());
            for variant in ["low", "medium_high", "xhigh"] {
                let actual = context.clone().fact(format!("effort:{variant}"));
                let result = assemble_with_context(
                    model,
                    "scenario",
                    "review_depth",
                    variant,
                    18_000,
                    &actual,
                );
                assert_eq!(result.selected.len(), 1);
                assert!(
                    result
                        .text
                        .contains(&format!("Native review depth: {variant}."))
                );
                for other in ["low", "medium_high", "xhigh"] {
                    if other == variant {
                        continue;
                    }
                    assert!(
                        assemble_with_context(
                            model,
                            "scenario",
                            "review_depth",
                            other,
                            18_000,
                            &actual
                        )
                        .text
                        .is_empty()
                    );
                }
            }
        }
    }

    #[test]
    fn prompt_legacy_review_modes_cannot_leak_into_the_unscoped_review_slot() {
        assert!(scenario("claude", "review").is_empty());
        for fragment in fragments()
            .iter()
            .filter(|fragment| fragment.family == "claude" && fragment.status == "conditional")
        {
            if fragment.id.contains("agent-prompt-code-review-part-") {
                assert_ne!(fragment.target, "review", "{}", fragment.id);
                assert!(
                    fragment.gates.iter().any(|gate| gate == "operation:review"),
                    "{}",
                    fragment.id
                );
            }
        }
        let context = PromptContext::default()
            .fact("operation:review")
            .fact("review_level:medium");
        let medium = assemble_with_context(
            "claude",
            "scenario",
            "review_focus",
            "medium",
            6_000,
            &context,
        );
        assert_eq!(medium.selected.len(), 1);
        assert!(medium.text.contains("medium precision"));
        assert!(
            assemble_with_context(
                "claude",
                "scenario",
                "review_focus",
                "high",
                6_000,
                &context
            )
            .text
            .is_empty()
        );
    }
}
