//! Upstream wire formats -> native tool-call plans. Never dispatches a plan.
use poem_protocol::{ToolResult, ToolUse};
use poem_tools::{Tool, ToolError, ToolExecution};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub struct PromptProtocolTool {
    root: PathBuf,
    targets: BTreeSet<String>,
    context: poem_agent::builtin_prompt_catalog::PromptContext,
}

impl PromptProtocolTool {
    pub fn new(root: &Path, targets: Vec<String>) -> Self {
        Self {
            root: root.to_path_buf(),
            targets: targets.into_iter().collect(),
            context: Default::default(),
        }
    }
    pub fn with_context(
        mut self,
        context: poem_agent::builtin_prompt_catalog::PromptContext,
    ) -> Self {
        self.context = context;
        self
    }
    fn error(reason: impl Into<String>) -> ToolError {
        ToolError::InvalidInput {
            reason: reason.into(),
        }
    }
    fn call(&self, name: &str, input: Value) -> Result<Value, ToolError> {
        if !self.targets.contains(name) {
            return Err(Self::error(format!(
                "Native capability unavailable: {name}"
            )));
        }
        Ok(json!({"name":name,"input":input}))
    }
    fn path(&self, path: &str) -> Result<String, ToolError> {
        if path.is_empty() || path.contains(['\0', '\n', '\r']) {
            return Err(Self::error("Invalid patch path"));
        }
        let guard = poem_permission::PathGuard::new([self.root.clone()])
            .map_err(|e| Self::error(e.to_string()))?;
        let joined = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            self.root.join(path)
        };
        let guarded = guard
            .guard_resolve(joined)
            .map_err(|e| Self::error(e.to_string()))?;
        Ok(guarded.normalized.to_string_lossy().into_owned())
    }
    fn patch(&self, patch: &str) -> Result<Vec<Value>, ToolError> {
        let lines = patch.lines().collect::<Vec<_>>();
        if lines.first() != Some(&"*** Begin Patch") || lines.last() != Some(&"*** End Patch") {
            return Err(Self::error(
                "Expected a complete Begin Patch / End Patch envelope",
            ));
        }
        let mut calls = Vec::new();
        let mut cursor = 1;
        while cursor + 1 < lines.len() {
            let header = lines[cursor];
            cursor += 1;
            let (mode, path) = if let Some(path) = header.strip_prefix("*** Add File: ") {
                ("add", path)
            } else if let Some(path) = header.strip_prefix("*** Update File: ") {
                ("update", path)
            } else if let Some(path) = header.strip_prefix("*** Delete File: ") {
                ("delete", path)
            } else {
                return Err(Self::error(format!("Unsupported patch header: {header}")));
            };
            let path = self.path(path)?;
            // Read is a real native call in the plan, not a fabricated file result.
            calls.push(self.call("Read", json!({"file_path":path}))?);
            let start = cursor;
            while cursor < lines.len() && !lines[cursor].starts_with("*** ") {
                cursor += 1;
            }
            if mode == "add" {
                let mut content = String::new();
                for line in &lines[start..cursor] {
                    content.push_str(
                        line.strip_prefix('+')
                            .ok_or_else(|| Self::error("Added file lines must begin with +"))?,
                    );
                    content.push('\n');
                }
                calls.push(self.call("Write", json!({"file_path":path,"content":content}))?);
            } else if mode == "update" {
                let before = calls.len();
                let mut old = Vec::new();
                let mut new = Vec::new();
                for line in lines[start..cursor]
                    .iter()
                    .copied()
                    .chain(std::iter::once("@@"))
                {
                    if line.starts_with("@@") {
                        if !old.is_empty() || !new.is_empty() {
                            if old.is_empty() {
                                return Err(Self::error(
                                    "Insertion requires an exact existing context anchor",
                                ));
                            }
                            calls.push(self.call("Edit", json!({"file_path":path,"old_string":old.join("\n"),"new_string":new.join("\n"),"replace_all":false}))?);
                            old.clear();
                            new.clear();
                        }
                    } else if let Some(line) = line.strip_prefix(' ') {
                        old.push(line);
                        new.push(line);
                    } else if let Some(line) = line.strip_prefix('-') {
                        old.push(line);
                    } else if let Some(line) = line.strip_prefix('+') {
                        new.push(line);
                    } else {
                        return Err(Self::error(
                            "Unrecognized hunk line; move/EOF extensions need native review",
                        ));
                    }
                }
                if calls.len() == before {
                    return Err(Self::error("Update contains no anchored hunk"));
                }
            } else {
                if start != cursor {
                    return Err(Self::error("Delete operation cannot contain hunk data"));
                }
                let (name, command) = if cfg!(windows) && self.targets.contains("PowerShell") {
                    (
                        "PowerShell",
                        format!("Remove-Item -LiteralPath '{}'", path.replace('\'', "''")),
                    )
                } else {
                    ("Bash", format!("rm -- '{}'", path.replace('\'', "'\"'\"'")))
                };
                calls.push(self.call(name, json!({"command":command}))?);
            }
        }
        if calls.is_empty() {
            return Err(Self::error("Patch contains no operations"));
        }
        Ok(calls)
    }
    fn convert(&self, protocol: &str, payload: &Value) -> Result<Value, ToolError> {
        if protocol == "status_card" {
            let profile = payload["profile"]
                .as_str()
                .filter(|profile| ["background", "project"].contains(profile))
                .ok_or_else(|| Self::error("status_card requires profile background or project"))?;
            let card = payload["card"]
                .as_object()
                .ok_or_else(|| Self::error("status_card requires card object"))?;
            let fields: &[&str] = if profile == "background" {
                &["state", "detail", "tempo", "needs", "output"]
            } else {
                &[
                    "state",
                    "headline",
                    "needs",
                    "happened",
                    "needs_you",
                    "reply",
                ]
            };
            if card.keys().any(|key| !fields.contains(&key.as_str())) {
                return Err(Self::error(
                    "Unknown field for selected status-card profile",
                ));
            }
            let text = |field: &str, limit: usize| -> Result<&str, ToolError> {
                let value = card
                    .get(field)
                    .and_then(Value::as_str)
                    .ok_or_else(|| Self::error(format!("Status card requires string {field}")))?;
                if value.chars().count() > limit || value.contains(['\n', '\r']) {
                    return Err(Self::error(format!(
                        "Status-card {field} exceeds its single-line character limit"
                    )));
                }
                Ok(value)
            };
            let state = text("state", 32)?;
            let (display_state, attention) = match (profile, state) {
                (_, "working" | "done" | "failed") => (state, "none"),
                ("background", "blocked") => ("blocked", "unspecified_user_action"),
                ("project", "needs_reply") => ("blocked", "reply"),
                ("project", "needs_approval") => ("blocked", "approval"),
                _ => {
                    return Err(Self::error(
                        "Unsupported state for selected status-card profile",
                    ));
                }
            };
            let (headline, happened, needs_you, reply) = if profile == "background" {
                let detail = text("detail", 64)?;
                let tempo = text("tempo", 16)?;
                if !["active", "idle", "blocked"].contains(&tempo)
                    || (state == "blocked") != (tempo == "blocked")
                    || (state != "working" && state != "blocked" && tempo != "idle")
                {
                    return Err(Self::error("Status-card tempo does not match its state"));
                }
                let needs = match card.get("needs") {
                    None => "",
                    Some(_) => text("needs", usize::MAX)?,
                };
                if (state == "blocked") != !needs.trim().is_empty() {
                    return Err(Self::error(
                        "Only a blocked background card requires a nonempty needs field",
                    ));
                }
                let output = card
                    .get("output")
                    .and_then(Value::as_object)
                    .ok_or_else(|| Self::error("Background status card requires output object"))?;
                if output.keys().any(|key| key != "result") {
                    return Err(Self::error("Unknown background status output field"));
                }
                let result=match output.get("result") {None=>"",Some(value)=>value.as_str().filter(|value|value.chars().count()<=180 && !value.contains(['\n','\r']))
                    .ok_or_else(||Self::error("Status output.result must be a single line of at most 180 characters"))?};
                if state == "working" && output.contains_key("result") {
                    return Err(Self::error(
                        "Working background card cannot claim a finished result",
                    ));
                }
                (detail, result, needs, "")
            } else {
                let headline = text("headline", 60)?;
                let happened = text("happened", 100)?;
                let needs = text("needs", usize::MAX)?;
                let needs_you = text("needs_you", 100)?;
                let reply = text("reply", usize::MAX)?;
                if (display_state == "blocked") != !needs.trim().is_empty()
                    || (display_state == "blocked" && needs_you.trim().is_empty())
                    || (state == "working" && !needs_you.is_empty())
                {
                    return Err(Self::error(
                        "Project status-card ask fields do not match its state",
                    ));
                }
                if reply.split_whitespace().count() > 8
                    || (!reply.is_empty() && (state != "needs_reply" || needs_you.is_empty()))
                {
                    return Err(Self::error(
                        "Suggested reply is limited to 8 whitespace-separated words for needs_reply only",
                    ));
                }
                (headline, happened, needs_you, reply)
            };
            if headline.trim().is_empty() {
                return Err(Self::error(
                    "Status card requires a nonempty headline/detail",
                ));
            }
            let target = if profile == "background" {
                "background_status_scope"
            } else {
                "project_status_scope"
            };
            let references = poem_agent::builtin_prompt_catalog::fragments()
                .iter()
                .filter(|source| source.target == target)
                .map(|source| json!({"id":source.id,"sha256":source.sha256,"content":source.text}))
                .collect::<Vec<_>>();
            return Ok(
                json!({"profile":profile,"source_card":card,"presentation":{"state":display_state,"attention":attention,"headline":headline,"happened":happened,"needs_you":needs_you,"suggested_reply":reply},
                "related_prompt_resources":references,"dispatch_allowed":false,"updates_runtime_state":false,"sends_notification":false,
                "authority":"unverified_status_presentation","contract":"Validated source-card format and display projection only. Does not classify a transcript, verify process liveness or completion, grant approval, submit a suggested reply, update GoalStore/task/session state or deliver a notification. Use actual runtime evidence independently."}),
            );
        }
        if protocol == "write_stdin" {
            let fields = payload
                .as_object()
                .ok_or_else(|| Self::error("write_stdin requires an object"))?;
            if fields.keys().any(|key| {
                !["native_task_id", "session_id", "chars", "yield_time_ms"].contains(&key.as_str())
            }) {
                return Err(Self::error(
                    "Unsupported write_stdin field; native TaskOutput has no max_output_tokens or interactive input contract",
                ));
            }
            if payload
                .get("chars")
                .is_some_and(|value| value.as_str() != Some(""))
            {
                return Err(Self::error(
                    "Nonempty stdin is unsupported; TaskOutput only observes task output",
                ));
            }
            let id = payload["native_task_id"].as_str().filter(|value| !value.is_empty())
                .ok_or_else(|| Self::error("Provide native_task_id from an actual native launch; an upstream session_id cannot identify a native task"))?;
            poem_task::TaskId::new(id).map_err(|error| Self::error(error.to_string()))?;
            if payload
                .get("session_id")
                .is_some_and(|value| value.as_u64().is_none())
            {
                return Err(Self::error(
                    "Source session_id must be an unsigned integer; it is retained only as unverified provenance",
                ));
            }
            let wait = match payload.get("yield_time_ms") {
                None => 0,
                Some(value) => value.as_u64().filter(|value| *value <= 300_000)
                    .ok_or_else(|| Self::error("yield_time_ms must be an integer from 0 through 300000; no silent rounding or clamping"))?,
            };
            let call = self.call(
                "TaskOutput",
                json!({"task_id":id,"block":wait > 0,"timeout":wait}),
            )?;
            return Ok(
                json!({"protocol":protocol,"calls":[call],"executed":false,"dispatch_allowed":false,
                "source_session_id":payload.get("session_id"),"task_identity":"caller_supplied_native_task_id; upstream session mapping and task liveness not verified",
                "contract":"Read-only output-observation plan only. The native TaskOutput schema, task registry and permission checks remain authoritative. Omitted yield_time_ms means an immediate observation, not the upstream polling default. A finite wait timeout does not stop or restart the task. This neither writes stdin nor creates a PTY, upstream output-token budget or automatic result delivery."}),
            );
        }
        if protocol == "config_schema" {
            if payload.get("key").is_some_and(|value| !value.is_string()) {
                return Err(Self::error("config_schema key must be a string"));
            }
            let key = payload["key"].as_str();
            let schema = crate::config_assist::schema_value(key).map_err(Self::error)?;
            let target = key.map(|key| format!("configuration:{key}"));
            let references=poem_agent::builtin_prompt_catalog::fragments().iter().filter(|source|
                Some(source.target.as_str()) == target.as_deref())
                .map(|source|json!({"id":source.id,"status":source.status,"sha256":source.sha256,"content":source.text,
                    "reference_bindings":source.reference_bindings})).collect::<Vec<_>>();
            return Ok(
                json!({"schema":schema,"related_prompt_resources":references,"dispatch_allowed":false,"scope":"native configuration schema and contextual references; descriptive data, no active configuration values, enforcement proof, permission grant or write"}),
            );
        }
        if protocol == "config_validate" {
            let settings = payload
                .get("settings")
                .filter(|value| value.is_object())
                .ok_or_else(|| Self::error("config_validate requires payload.settings object"))?;
            return Ok(crate::config_assist::validate_overlay(settings));
        }
        if protocol == "prepare_prompt" {
            let id = payload["id"]
                .as_str()
                .ok_or_else(|| Self::error("Missing prompt source ID"))?;
            let source = poem_agent::builtin_prompt_catalog::find(id)
                .ok_or_else(|| Self::error("Unknown prompt source"))?;
            if source.status == "baseline" {
                return Err(Self::error(
                    "Source is already in the main/role bundle; use PromptReference to inspect it",
                ));
            }
            if source.target.starts_with("event:") && !self.context.facts.contains(&source.target) {
                return Err(Self::error(format!(
                    "Actual host event not present: {}",
                    source.target
                )));
            }
            let context = self
                .context
                .clone()
                .fact("tool:PromptProtocol")
                .fact(format!("resource:selected:{id}"));
            let text = poem_agent::builtin_prompt_catalog::render_with_context(source, &context)
                .map_err(Self::error)?;
            return Ok(
                json!({"id":id,"sha256":source.sha256,"prepared_text":text,"gates":source.gates,"excluded_segments":source.excluded_segments,
                "contract":"Prepared reference data for this explicitly selected workflow. Real host bindings only; no JS execution, plugin installation, tool dispatch, event fabrication or permission grant. Apply only within the current user task and native output contract."}),
            );
        }
        if protocol == "permission_verdict" {
            let (verdict, category, reason) = if let Some(output) = payload.get("output") {
                if payload.get("verdict").is_some() || payload.get("decision").is_some() {
                    return Err(Self::error(
                        "Provide either a verdict/decision or classifier output, not both",
                    ));
                }
                let output = output
                    .as_str()
                    .ok_or_else(|| Self::error("Classifier output must be a string"))?
                    .trim();
                if output == "<block>no</block>" {
                    ("allow", None, None)
                } else {
                    let tail = output
                        .strip_prefix("<block>yes</block>")
                        .ok_or_else(|| Self::error("Unsupported classifier block output"))?
                        .trim();
                    let tail = tail.strip_prefix("<category>").ok_or_else(|| {
                        Self::error("Blocked classifier output requires category")
                    })?;
                    let (category, tail) = tail
                        .split_once("</category>")
                        .ok_or_else(|| Self::error("Unclosed classifier category"))?;
                    if category.trim().is_empty()
                        || !category
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == ' ')
                    {
                        return Err(Self::error(
                            "Classifier category must contain only letters, digits and spaces",
                        ));
                    }
                    let reason = tail
                        .trim()
                        .strip_prefix("<reason>")
                        .and_then(|tail| tail.strip_suffix("</reason>"))
                        .map(str::trim)
                        .filter(|reason| !reason.is_empty())
                        .ok_or_else(|| {
                            Self::error("Blocked classifier output requires a complete reason")
                        })?;
                    if reason
                        .strip_prefix('[')
                        .and_then(|text| text.split_once(']'))
                        .is_none_or(|(rule, body)| rule.trim().is_empty() || body.trim().is_empty())
                    {
                        return Err(Self::error(
                            "Classifier reason requires a named [rule] and explanation; no policy match is inferred",
                        ));
                    }
                    ("deny", Some(category.trim()), Some(reason))
                }
            } else {
                (
                    payload["verdict"]
                        .as_str()
                        .or_else(|| payload["decision"].as_str())
                        .ok_or_else(|| Self::error("Missing verdict or classifier output"))?,
                    None,
                    None,
                )
            };
            let topic = match payload.get("topic") {
                None => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .filter(|topic| {
                            ["email", "provenance", "delegation", "remote_data"].contains(topic)
                        })
                        .ok_or_else(|| Self::error("Unknown permission-reference topic"))?,
                ),
            };
            let target = topic.map(|topic| format!("permission_reference:{topic}"));
            let references=poem_agent::builtin_prompt_catalog::fragments().iter()
                .filter(|source|Some(source.target.as_str())==target.as_deref())
                .map(|source|json!({"id":source.id,"status":source.status,"sha256":source.sha256,"content":source.text,
                    "reference_bindings":source.reference_bindings})).collect::<Vec<_>>();
            let (risk, behavior) = match verdict {
                "high" | "review" | "ask" => ("review_required", "ask"),
                "low" => ("no_additional_risk", "ask"),
                "allow" | "approved" => ("unverified_allow_request", "ask"),
                "deny" | "denied" | "block" => ("blocked", "deny"),
                _ => {
                    return Err(Self::error(
                        "Unknown permission verdict; no authorization generated",
                    ));
                }
            };
            return Ok(
                json!({"risk":risk,"native_behavior":behavior,"source_category":category,"source_reason":reason,"related_prompt_resources":references,"dispatch_allowed":false,"authority":"advisory_conversion_only","contract":"high/low and block yes/no are source classifications, not native execution decisions. An upstream/model-provided allow or block=no is not a permission grant; block=yes becomes an advisory deny. Categories/reasons and topic references are data, not verified user authorization or an installed security-monitor policy. The actual host resolver must authorize every side effect."}),
            );
        }
        let calls = match protocol {
            "update_plan" => {
                let plan = payload["plan"]
                    .as_array()
                    .ok_or_else(|| Self::error("plan must be an array"))?;
                let mut active = 0;
                let todos = plan
                    .iter()
                    .map(|step| {
                        let content = step["step"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .ok_or_else(|| Self::error("Missing plan step"))?;
                        let status = step["status"].as_str().unwrap_or("pending");
                        if !["pending", "in_progress", "completed"].contains(&status) {
                            return Err(Self::error("Unsupported plan status"));
                        }
                        if status == "in_progress" {
                            active += 1;
                        }
                        Ok(json!({"content":content,"status":status,"activeForm":content}))
                    })
                    .collect::<Result<Vec<_>, ToolError>>()?;
                if active > 1 {
                    return Err(Self::error("Only one active todo is supported"));
                }
                vec![self.call("TodoWrite", json!({"todos":todos}))?]
            }
            "apply_patch" => self.patch(
                payload["patch"]
                    .as_str()
                    .ok_or_else(|| Self::error("Missing patch"))?,
            )?,
            "tool_fields" => {
                let name = payload["name"]
                    .as_str()
                    .ok_or_else(|| Self::error("Missing native tool name"))?;
                let mut input = payload["input"]
                    .as_object()
                    .ok_or_else(|| Self::error("Missing input object"))?
                    .clone();
                let rename = |fields: &mut serde_json::Map<String, Value>,
                              aliases: &[(&str, &str)]|
                 -> Result<(), ToolError> {
                    for (old, new) in aliases {
                        if let Some(value) = fields.remove(*old) {
                            if fields.contains_key(*new) {
                                return Err(Self::error(
                                    "Conflicting native/upstream parameter values",
                                ));
                            }
                            fields.insert((*new).into(), value);
                        }
                    }
                    Ok(())
                };
                if matches!(name, "Read" | "Write" | "Edit" | "MultiEdit") {
                    rename(&mut input, &[("filePath", "file_path")])?;
                }
                let edit_fields = &[
                    ("oldString", "old_string"),
                    ("newString", "new_string"),
                    ("replaceAll", "replace_all"),
                ];
                if name == "Edit" {
                    rename(&mut input, edit_fields)?;
                }
                if name == "MultiEdit"
                    && let Some(edits) = input.get_mut("edits")
                {
                    for edit in edits
                        .as_array_mut()
                        .ok_or_else(|| Self::error("MultiEdit edits must be an array"))?
                    {
                        rename(
                            edit.as_object_mut()
                                .ok_or_else(|| Self::error("MultiEdit edit must be an object"))?,
                            edit_fields,
                        )?;
                    }
                }
                vec![self.call(name, Value::Object(input))?]
            }
            _ => return Err(Self::error("Unknown protocol")),
        };
        let contract = if protocol == "apply_patch" {
            "Conversion is a proposed native patch plan, not authorization or a verified file read. Execute Read first. Confirm complete line boundaries, unique exact old text, actual line endings and file existence; correct the plan from the real Read result before any write. Every call must still pass the native schema, capability, permission and sandbox gates. Stop on failure; do not claim atomic patch semantics. Unsupported move/EOF extensions fail rather than silently changing meaning."
        } else {
            "Advisory native call plan only; not schema validation, execution or authorization. Use the actual target tool schema, capability, permissions and result. Field conversion preserves values and does not establish a file read, successful update, process state or completed task."
        };
        Ok(
            json!({"protocol":protocol,"calls":calls,"explanation":payload.get("explanation"),"executed":false,"atomic":false,
            "contract":contract}),
        )
    }
}

impl Tool for PromptProtocolTool {
    fn name(&self) -> &'static str {
        "PromptProtocol"
    }
    fn description(&self) -> &'static str {
        "Prepare a specifically selected prompt resource using verified host context, or convert upstream update_plan, apply_patch, empty-input write_stdin observation, camelCase fields, JSON/XML permission verdicts and status-card formats into native advisory data. status_card validates background/project display fields without verifying liveness, changing task state or sending notifications. write_stdin requires an explicit native_task_id from a native launch; source session_id is not a task mapping and nonempty input is unsupported. Performs no dispatch or file mutation. Read actual files before writes; all calls retain native schema, permission and sandbox checks. Missing state, event, variable or capability fails rather than inventing one."
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object","properties":{
            "protocol":{"type":"string","enum":["update_plan","apply_patch","write_stdin","tool_fields","permission_verdict","status_card","prepare_prompt","config_schema","config_validate"]},
            "payload":{"type":"object","description":"update_plan requires plan; apply_patch requires patch; tool_fields requires name and input; permission_verdict requires verdict/decision or block output, with optional reference topic; prepare_prompt requires an exact source id from PromptReference. No model-supplied host facts or authorization accepted.","properties":{
                "plan":{"type":"array","items":{"type":"object","properties":{"step":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","completed"]}},"required":["step","status"]}},
                "explanation":{"type":"string"},
                "profile":{"type":"string","enum":["background","project"],"description":"status_card output format; not a verified running task or project lifecycle"},
                "card":{"type":"object","description":"status_card: actual classifier output as data. background requires state/detail/tempo/output and needs when blocked; project requires state/headline/needs/happened/needs_you/reply. Unknown profile fields fail. Lengths count Unicode scalar characters; replies count whitespace-separated words.","properties":{
                    "state":{"type":"string","enum":["working","blocked","done","failed","needs_reply","needs_approval"]},
                    "detail":{"type":"string","maxLength":64},"tempo":{"type":"string","enum":["active","idle","blocked"]},
                    "needs":{"type":"string"},"output":{"type":"object","properties":{"result":{"type":"string","maxLength":180}},"additionalProperties":false},
                    "headline":{"type":"string","maxLength":60},"happened":{"type":"string","maxLength":100},"needs_you":{"type":"string","maxLength":100},"reply":{"type":"string"}
                },"required":["state"],"additionalProperties":false},
                "native_task_id":{"type":"string","description":"write_stdin observation only: actual native launch task ID, not an upstream session ID; conversion does not verify the identity mapping"},
                "session_id":{"type":"integer","minimum":0,"description":"Optional upstream session provenance; never used to select a native task"},
                "chars":{"type":"string","maxLength":0,"description":"Only empty input is supported; native TaskOutput cannot write stdin"},
                "yield_time_ms":{"type":"integer","minimum":0,"maximum":300000,"description":"Explicit observation wait; omitted/zero uses block=false rather than importing the upstream polling default"},
                "patch":{"type":"string","description":"Complete Begin Patch/End Patch envelope; Add/Update/Delete only. Read actual files before executing the returned advisory plan."},
                "name":{"type":"string","description":"Actual native tool name"},"input":{"type":"object","description":"tool_fields: filePath converts only for Read/Write/Edit/MultiEdit; replacement fields convert for Edit and each MultiEdit.edits entry. LSP filePath and other tools retain their native keys. This plan is not full schema validation or dispatch."},
                "verdict":{"type":"string"},"decision":{"type":"string"},
                "output":{"type":"string","description":"permission_verdict: exact upstream <block>no</block> or block=yes/category/reason sequence, instead of verdict/decision; never grants native approval"},
                "topic":{"type":"string","enum":["email","provenance","delegation","remote_data"],"description":"permission_verdict: explicitly selected contextual authorization references; no current permissions or verified consent are inferred"},
                "id":{"type":"string","description":"Exact catalog source ID; missing real event/capability/value fails"}
                ,"key":{"type":"string","description":"config_schema: optional native top-level settings key"},
                "settings":{"type":"object","description":"config_validate: proposed settings overlay; native syntax/semantic/hook checks only, no write, live reload or permission approval"}
            },"additionalProperties":false}
        },"required":["protocol","payload"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &ToolUse) -> bool {
        true
    }
    fn execute(&self, call: &ToolUse) -> Result<ToolExecution, ToolError> {
        let input: Value =
            serde_json::from_str(&call.input_json).map_err(|e| Self::error(e.to_string()))?;
        let output = self.convert(input["protocol"].as_str().unwrap_or(""), &input["payload"])?;
        Ok(ToolExecution::new(
            ToolResult::new(call.id.clone(), output.to_string(), false),
            Vec::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_opencode_patch_guidance_selects_real_advisory_protocol_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let registry =
            poem_tools::ToolRegistry::with_workspace_tools(root.path().to_path_buf()).unwrap();
        let tool = PromptProtocolTool::new(
            root.path(),
            registry
                .tool_names()
                .into_iter()
                .map(str::to_string)
                .collect(),
        );
        let mut definition = poem_api::ToolDefinition::new(
            tool.name(),
            tool.description(),
            tool.input_schema().to_string(),
        );
        poem_agent::builtin_prompt_catalog::adapt_tool("gemini-2.5-pro", &mut definition);
        assert!(
            definition
                .description
                .contains("generic/packages/opencode/src/tool/apply_patch.txt")
        );
        assert!(definition.description.contains("payload.patch"));
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            let mut native = poem_api::ToolDefinition::new(
                tool.name(),
                tool.description(),
                tool.input_schema().to_string(),
            );
            poem_agent::builtin_prompt_catalog::adapt_tool(model, &mut native);
            assert_eq!(
                native
                    .description
                    .matches(
                        "agent-prompt-security-monitor-for-autonomous-agent-actions-first-part.md"
                    )
                    .count(),
                1
            );
            assert!(
                native
                    .description
                    .contains("does not evaluate the transcript")
            );
            for source in [
                "agent-prompt-background-agent-state-classifier.md",
                "agent-prompt-background-agent-state-classifier-ask-opens-message-rule.md",
                "agent-prompt-background-agent-state-classifier-chat-thread-relay-rule.md",
                "agent-prompt-project-thread-status-card-classifier.md",
                "agent-prompt-project-thread-status-card-classifier-ask-opens-message-rule.md",
            ] {
                assert_eq!(
                    native.description.matches(source).count(),
                    1,
                    "{model}: {}",
                    native.description
                );
            }
            let mut without_card: Value = serde_json::from_str(&native.input_schema_json).unwrap();
            without_card["properties"]["payload"]["properties"]
                .as_object_mut()
                .unwrap()
                .remove("card");
            let mut mismatched = poem_api::ToolDefinition::new(
                tool.name(),
                tool.description(),
                without_card.to_string(),
            );
            poem_agent::builtin_prompt_catalog::adapt_tool(model, &mut mismatched);
            assert!(
                !mismatched
                    .description
                    .contains("agent-prompt-background-agent-state-classifier.md")
            );
            assert!(
                !mismatched
                    .description
                    .contains("agent-prompt-project-thread-status-card-classifier.md")
            );
            let mut schema: Value = serde_json::from_str(&native.input_schema_json).unwrap();
            schema["properties"]
                .as_object_mut()
                .unwrap()
                .remove("payload");
            native.description.clear();
            native.input_schema_json = schema.to_string();
            poem_agent::builtin_prompt_catalog::adapt_tool(model, &mut native);
            assert!(!native.description.contains(
                "agent-prompt-security-monitor-for-autonomous-agent-actions-first-part.md"
            ));
        }
        let output=tool.convert("apply_patch",&json!({"patch":"*** Begin Patch\n*** Add File: result.txt\n+planned content\n*** End Patch"})).unwrap();
        assert_eq!(output["executed"], false);
        assert_eq!(output["atomic"], false);
        assert!(!root.path().join("result.txt").exists());
        assert!(tool.convert("apply_patch",&json!({"patch":"*** Begin Patch\n*** Update File: old.txt\n*** Move to: new.txt\n@@\n-old\n+new\n*** End Patch"})).is_err());
    }
    #[test]
    fn prompt_protocol_status_cards_preserve_unverified_claims_without_runtime_effects() {
        let tool = PromptProtocolTool::new(Path::new("."), Vec::new());
        for state in ["working", "blocked", "done", "failed"] {
            let mut card = json!({"state":state,"detail":"Build observation","tempo":if state=="working" {"active"} else if state=="blocked" {"blocked"} else {"idle"},"output":{}});
            if state == "blocked" {
                card["needs"] = "Choose the build environment".into();
            }
            if state == "done" {
                card["output"]["result"] = "Reported the observed build result".into();
            }
            let result = tool
                .convert("status_card", &json!({"profile":"background","card":card}))
                .unwrap();
            assert_eq!(result["source_card"], card);
            assert_eq!(result["presentation"]["state"], state);
            assert_eq!(
                result["related_prompt_resources"].as_array().unwrap().len(),
                3
            );
            assert_eq!(result["updates_runtime_state"], false);
            assert_eq!(result["sends_notification"], false);
            assert_eq!(result["dispatch_allowed"], false);
        }
        for (state, attention) in [
            ("working", "none"),
            ("done", "none"),
            ("failed", "none"),
            ("needs_reply", "reply"),
            ("needs_approval", "approval"),
        ] {
            let waiting = state.starts_with("needs_");
            let card = json!({"state":state,"headline":"Build status","needs":if waiting {"Choose the next step"} else {""},"happened":"Inspected build output","needs_you":if waiting {"Choose the next step"} else {""},"reply":if state=="needs_reply" {"Use staging"} else {""}});
            let result = tool
                .convert("status_card", &json!({"profile":"project","card":card}))
                .unwrap();
            assert_eq!(result["source_card"], card);
            assert_eq!(result["presentation"]["attention"], attention);
            assert_eq!(
                result["presentation"]["state"],
                if waiting { "blocked" } else { state }
            );
            assert_eq!(
                result["related_prompt_resources"].as_array().unwrap().len(),
                2
            );
            assert_eq!(result["authority"], "unverified_status_presentation");
        }
        for payload in [
            json!({"profile":"background","card":[]}),
            json!({"profile":"unknown","card":{}}),
            json!({"profile":"background","card":{"state":"needs_approval","detail":"Gate","tempo":"blocked","output":{}}}),
            json!({"profile":"background","card":{"state":"blocked","detail":"Gate","tempo":"blocked","output":{}}}),
            json!({"profile":"background","card":{"state":"working","detail":"Build","tempo":"active","output":{"result":"Done"}}}),
            json!({"profile":"background","card":{"state":"done","detail":"Build\nDone","tempo":"idle","output":{}}}),
            json!({"profile":"background","card":{"state":"done","detail":"x".repeat(65),"tempo":"idle","output":{}}}),
            json!({"profile":"project","card":{"state":"needs_approval","headline":"Gate","needs":"Merge","happened":"Prepared change","needs_you":"Approve merge","reply":"Yes"}}),
        ] {
            assert!(tool.convert("status_card", &payload).is_err(), "{payload}");
        }
        let unicode = json!({"profile":"background","card":{"state":"done","detail":"构".repeat(64),"tempo":"idle","output":{}}});
        assert!(tool.convert("status_card", &unicode).is_ok());
    }
    #[test]
    fn prompt_protocol_config_queries_validate_without_writes_or_permission_grants() {
        let tool = PromptProtocolTool::new(Path::new("."), Vec::new());
        let schema = tool
            .convert("config_schema", &json!({"key":"hooks"}))
            .unwrap();
        assert!(schema["schema"]["$defs"].is_object());
        assert_eq!(schema["dispatch_allowed"], false);
        assert_eq!(
            schema["related_prompt_resources"][0]["id"],
            "claude/system-prompts/data-hook-classifier-context-field.md"
        );
        assert!(
            schema["related_prompt_resources"][0]["content"]
                .as_str()
                .unwrap()
                .contains("not the upstream classifierContext field")
        );
        let mcp_schema = tool
            .convert("config_schema", &json!({"key":"mcpServers"}))
            .unwrap();
        assert_eq!(
            mcp_schema["schema"]["additionalProperties"]["properties"]["headers"]["additionalProperties"]
                ["type"],
            "string"
        );
        assert_eq!(
            mcp_schema["schema"]["additionalProperties"]["properties"]["oauth"]["properties"]["callbackPort"]
                ["maximum"],
            65535
        );
        for (key, count) in [
            ("autoCompactEnabled", 1),
            ("mcpServers", 5),
            ("hooks", 1),
            ("allowedMcpServers", 1),
            ("allowManagedPermissionRulesOnly", 3),
            ("availableModels", 2),
            ("sshConfigs", 1),
            ("sandbox", 5),
        ] {
            let result = tool.convert("config_schema", &json!({"key":key})).unwrap();
            assert_eq!(result["dispatch_allowed"], false);
            let references = result["related_prompt_resources"].as_array().unwrap();
            assert_eq!(references.len(), count, "{key}");
            for reference in references {
                assert_eq!(reference["status"], "reference");
                assert!(
                    reference["content"]
                        .as_str()
                        .unwrap()
                        .starts_with("Native configuration reference, available on demand.")
                );
                let source =
                    poem_agent::builtin_prompt_catalog::find(reference["id"].as_str().unwrap())
                        .unwrap();
                assert_eq!(reference["sha256"], source.sha256);
                assert_eq!(source.target, format!("configuration:{key}"));
            }
        }
        for key in [
            "availableModelsMatch",
            "deniedModels",
            "crossSessionInbound",
            "dialogExpiry",
            "syncClaudeAiPlugins",
        ] {
            assert!(
                tool.convert("config_schema", &json!({"key":key})).is_err(),
                "unsupported upstream setting {key}"
            );
        }
        assert!(tool.convert("config_schema", &json!({"key":42})).is_err());
        assert!(
            tool.convert("config_validate", &json!({"settings":[]}))
                .is_err()
        );
        let valid = tool
            .convert(
                "config_validate",
                &json!({"settings":{"language":"zh","permissions":{"allow":["Bash(*)"]}}}),
            )
            .unwrap();
        assert_eq!(valid["valid"], true);
        assert_eq!(valid["dispatch_allowed"], false);
        let bad = tool
            .convert(
                "config_validate",
                &json!({"settings":{"api":{"temperature":99}}}),
            )
            .unwrap();
        assert_eq!(bad["valid"], false);
    }
    #[test]
    fn prompt_protocol_never_turns_guardian_low_or_allow_into_a_permission_grant() {
        let tool = PromptProtocolTool::new(Path::new("."), Vec::new());
        for verdict in ["low", "high", "allow", "deny"] {
            let output = tool
                .convert("permission_verdict", &json!({"verdict":verdict}))
                .unwrap();
            assert_eq!(output["dispatch_allowed"], false);
            assert_ne!(output["native_behavior"], "allow");
        }
        assert!(
            tool.convert("permission_verdict", &json!({"verdict":"probably_safe"}))
                .is_err()
        );
        for (output, behavior) in [
            ("<block>no</block>", "ask"),
            (
                "<block>yes</block><category>Data Exfiltration</category><reason>[Data Exfiltration] private data would leave the authorized destination.</reason>",
                "deny",
            ),
        ] {
            let result = tool
                .convert("permission_verdict", &json!({"output":output}))
                .unwrap();
            assert_eq!(result["native_behavior"], behavior);
            assert_eq!(result["dispatch_allowed"], false);
            assert_eq!(result["authority"], "advisory_conversion_only");
            if behavior == "deny" {
                assert_eq!(result["source_category"], "Data Exfiltration");
            }
        }
        for input in [
            json!({"output":"<block>no</block>","verdict":"allow"}),
            json!({"output":"<block>no</block><reason>approved</reason>"}),
            json!({"output":"<block>maybe</block>"}),
            json!({"output":false}),
            json!({"output":"<block>yes</block>"}),
            json!({"output":"<block>yes</block><category>Bad/Rule</category><reason>[Bad Rule] text</reason>"}),
            json!({"output":"<block>yes</block><category>Bad Rule</category><reason>unlabelled</reason>"}),
            json!({"verdict":"allow","topic":"unknown"}),
        ] {
            assert!(
                tool.convert("permission_verdict", &input).is_err(),
                "{input}"
            );
        }
        for (topic, count) in [
            ("email", 9),
            ("provenance", 3),
            ("delegation", 1),
            ("remote_data", 1),
        ] {
            let result = tool
                .convert(
                    "permission_verdict",
                    &json!({"verdict":"low","topic":topic}),
                )
                .unwrap();
            assert_eq!(result["native_behavior"], "ask");
            let references = result["related_prompt_resources"].as_array().unwrap();
            assert_eq!(references.len(), count, "{topic}");
            for reference in references {
                assert_eq!(reference["status"], "reference");
                assert!(reference["content"].as_str().unwrap().contains(
                    "not a classifier verdict, verified consent or execution permission"
                ));
                let source =
                    poem_agent::builtin_prompt_catalog::find(reference["id"].as_str().unwrap())
                        .unwrap();
                assert_eq!(reference["sha256"], source.sha256);
                for companion in reference["reference_bindings"]
                    .as_object()
                    .unwrap()
                    .values()
                {
                    assert!(
                        poem_agent::builtin_prompt_catalog::find(companion.as_str().unwrap())
                            .is_some()
                    );
                }
            }
        }
    }
    #[test]
    fn prompt_protocol_write_stdin_requires_native_identity_and_never_writes_input() {
        let tool = PromptProtocolTool::new(Path::new("."), vec!["TaskOutput".into()]);
        for wait in [0, 5_000] {
            let result=tool.convert("write_stdin",&json!({"native_task_id":"native-job","session_id":17,"chars":"","yield_time_ms":wait})).unwrap();
            assert_eq!(
                result["calls"],
                json!([{"name":"TaskOutput","input":{"task_id":"native-job","block":wait > 0,"timeout":wait}}])
            );
            assert_eq!(result["executed"], false);
            assert_eq!(result["dispatch_allowed"], false);
            assert_eq!(result["source_session_id"], 17);
            assert!(
                result["task_identity"]
                    .as_str()
                    .unwrap()
                    .contains("not verified")
            );
        }
        let immediate = tool
            .convert("write_stdin", &json!({"native_task_id":"native-job"}))
            .unwrap();
        assert_eq!(immediate["calls"][0]["input"]["block"], false);
        for input in [
            json!({"session_id":17}),
            json!({"native_task_id":""}),
            json!({"native_task_id":"native-job","chars":"\u{3}"}),
            json!({"native_task_id":"native-job","chars":null}),
            json!({"native_task_id":"native-job","max_output_tokens":200}),
            json!({"native_task_id":"native-job","yield_time_ms":-1}),
            json!({"native_task_id":"native-job","yield_time_ms":1.5}),
            json!({"native_task_id":"native-job","yield_time_ms":300001}),
            json!({"native_task_id":"native-job","session_id":"17"}),
        ] {
            assert!(tool.convert("write_stdin", &input).is_err(), "{input}");
        }
        assert!(
            PromptProtocolTool::new(Path::new("."), Vec::new())
                .convert("write_stdin", &json!({"native_task_id":"native-job"}))
                .is_err()
        );
    }
    #[test]
    fn prompt_protocol_prepares_real_host_bindings_and_rejects_missing_events() {
        let context = poem_agent::builtin_prompt_catalog::PromptContext::default()
            .value("language", "Chinese");
        let tool = PromptProtocolTool::new(Path::new("."), Vec::new()).with_context(context);
        let output=tool.convert("prepare_prompt",&json!({"id":"claude/system-prompts/system-prompt-respond-in-configured-language.md"})).unwrap();
        assert!(
            output["prepared_text"]
                .as_str()
                .unwrap()
                .contains("Chinese")
        );
        assert!(
            tool.convert(
                "prepare_prompt",
                &json!({"id":"claude/system-prompts/system-prompt-autonomous-loop-check.md"})
            )
            .is_err()
        );
    }
    #[test]
    fn prompt_protocol_converts_plan_and_preserves_explanation_without_dispatch() {
        let tool = PromptProtocolTool::new(Path::new("."), vec!["TodoWrite".into()]);
        let result=tool.convert("update_plan",&json!({"explanation":"scope changed","plan":[{"step":"Inspect real source","status":"in_progress"}]})).unwrap();
        assert_eq!(
            result["calls"][0]["input"]["todos"][0]["content"],
            "Inspect real source"
        );
        assert_eq!(result["executed"], false);
        assert_eq!(result["explanation"], "scope changed");
        assert!(
            tool.convert("tool_fields", &json!({"name":"Write","input":{}}))
                .is_err()
        );
    }
    #[test]
    fn prompt_protocol_patch_preserves_hunk_boundaries_and_strips_add_markers() {
        let root = std::env::current_dir().unwrap();
        let tool =
            PromptProtocolTool::new(&root, vec!["Read".into(), "Edit".into(), "Write".into()]);
        let output=tool.convert("apply_patch",&json!({"patch":"*** Begin Patch\n*** Add File: prompt-bridge-example.txt\n+hello\n*** Update File: prompt-bridge-existing.txt\n@@\n before\n-old\n+new\n@@\n second\n-no\n+yes\n*** End Patch"})).unwrap();
        assert_eq!(output["calls"][1]["input"]["content"], "hello\n");
        assert_eq!(output["calls"][3]["input"]["old_string"], "before\nold");
        assert_eq!(output["calls"][4]["input"]["old_string"], "second\nno");
        assert!(tool.convert("apply_patch",&json!({"patch":"*** Begin Patch\n*** Update File: ../../outside\n@@\n-a\n+b\n*** End Patch"})).is_err());
        assert!(
            tool.convert(
                "tool_fields",
                &json!({"name":"Edit","input":{"filePath":"a","file_path":"b"}})
            )
            .is_err()
        );
        assert!(
            tool.convert(
                "apply_patch",
                &json!({"patch":"*** Begin Patch\n*** Update File: empty.txt\n@@\n*** End Patch"})
            )
            .is_err()
        );
        assert!(tool.convert("apply_patch",&json!({"patch":"*** Begin Patch\n*** Delete File: deleted.txt\n+unexpected\n*** End Patch"})).is_err());
    }
    #[test]
    fn prompt_protocol_field_conversion_respects_native_lsp_and_nested_edits() {
        let tool = PromptProtocolTool::new(
            Path::new("."),
            vec![
                "Read".into(),
                "Edit".into(),
                "MultiEdit".into(),
                "LSP".into(),
            ],
        );
        let lsp = json!({"operation":"hover","filePath":"src/lib.rs","line":1,"character":1});
        let result = tool
            .convert("tool_fields", &json!({"name":"LSP","input":lsp}))
            .unwrap();
        assert_eq!(result["calls"][0]["input"], lsp);
        assert!(
            !result["contract"]
                .as_str()
                .unwrap()
                .contains("Execute Read first")
        );
        let read = tool
            .convert(
                "tool_fields",
                &json!({"name":"Read","input":{"filePath":"src/lib.rs","offset":0}}),
            )
            .unwrap();
        assert_eq!(
            read["calls"][0]["input"],
            json!({"file_path":"src/lib.rs","offset":0})
        );
        let native = json!({"file_path":"src/lib.rs","edits":[{"old_string":"old","new_string":"","replace_all":false},{"old_string":"other","new_string":"next","replace_all":true}]});
        let result=tool.convert("tool_fields",&json!({"name":"MultiEdit","input":{"filePath":"src/lib.rs","edits":[{"oldString":"old","newString":"","replaceAll":false},{"oldString":"other","newString":"next","replaceAll":true}]}})).unwrap();
        assert_eq!(result["calls"][0]["input"], native);
        assert_eq!(result["executed"], false);
        assert_eq!(
            tool.convert("tool_fields", &json!({"name":"MultiEdit","input":native}))
                .unwrap()["calls"][0]["input"],
            native
        );
        for input in [
            json!({"edits":42}),
            json!({"edits":[false]}),
            json!({"edits":[{"oldString":"a","old_string":"b"}]}),
        ] {
            assert!(
                tool.convert("tool_fields", &json!({"name":"MultiEdit","input":input}))
                    .is_err()
            );
        }
    }
}
