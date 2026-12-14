"""Generate source-by-source prompt, tool and consumer evidence, without claiming execution."""
from pathlib import Path
from collections import Counter
import hashlib
import json
import re
from prompt_native_tool_rules import RULES as NATIVE_TOOL_RULES
from prompt_opencode_tool_rules import PREFIX as OPENCODE_TOOL_PREFIX, TOOLS as OPENCODE_TOOL_RULES

ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "audits/prompts/2026-10-30"
CATALOG = ROOT / "crates/poem-agent/src/builtin_prompts"
SCENARIOS = {
    'tool_input_replacement':'Actual PreToolUse HookPermissionDecision Allow/Ask with Some(updated_input), or UpdatedInput -> per-call factual notice with actual tool name before subsequent permission handling. Native input/results/rules remain authoritative. No raw parameter dump, semantic-difference claim, upstream no-verdict classifier, other-call invalidation, automatic replay, cancellation or no-effects assertion; two equivalent source variants deduplicate.',
    'permission_boundary':'Actual Core permission_ask/permission_denied host event -> withheld-permission fact and model-side non-circumvention/outcome guidance alongside the primary event source. Does not run an upstream classifier, parse private thinking/XML verdicts, grant an override or prove cross-tool enforcement coverage.',
    'permission_followthrough':'Same actual native Ask/Deny event -> authorized independent work, concrete necessary consent and unresolved-blocker accounting. No auto-mode verdict, invented held-ask queue, automatic rule change, rerouted prohibited effect or fake approval.',
    'chrome_connection_scope':'Actual canonical native Chrome computer/navigate/upload_image object/schema gate -> advertised-browser readiness and observed connection/auth/site-permission guidance. Two equivalent upstream enable variants deduplicate; no native enable-browser API, app-browser identity, automatic next-turn tool arrival or file-access grant is claimed.',
    'chrome_browser_selection':'Same actual native Chrome declaration boundary -> preserve selected context and handle a real browser-choice/switch request using observed names/IDs and actual selectors. No list_connected_browsers/select_browser/switch_browser backend, guessed device ID, forced picker or tab-to-device alias is created.',
    'chrome_sequential_actions':'Same native Chrome declaration boundary -> actual standalone browser calls in dependency order with real per-operation permissions and state checks. Not BrowserBatch, a single round trip, parallel mutations, guaranteed image interleaving or atomic rollback.',
    'advisory_consultation_scope':'Actual native Agent prompt:string/model:string declaration -> scoped advisory consultation with explicit evidence, actual role/model capability and task/result lifecycle. Missing-purpose Claude fallback supplements primary Agent guidance. No zero-argument Advisor API, automatic full-history forwarding, stronger-model assumption, forced consultation quota, model override, commit or publication grant.',
    'chrome_upload_image':'Actual canonical mcp__poemai-in-chrome__upload_image object declaration at model boundary -> native extension screenshot upload guidance; exact provider schema remains unchanged. Requires observed capture/target and existing site permissions; no invented screenshot lifetime, desktop/image-source alias, successful upload, submission or publication.',
    'peer_file_reference_scope':'Actual native SendMessage to/summary and string message union -> authorized shared-filesystem path/text handoff guidance and real delivery_status semantics. Does not implement SendFile file-byte transfer, remote placement, per-file/count limits or checksum verification; a separately available transfer backend is required when recipient cannot access the source.',
    'shell_execution_scope':'Actual native Shell/Bash/PowerShell command:string declaration -> source-family-selected execution location guidance. Uses advertised backend/cwd and independently observed remote capabilities; no _host alias, attached-machine list, offline event, auto-reroute, installation on another machine or scheduler is inferred.',
    'attachment_access_scope':'Actual native Read file_path/offset/limit declaration -> standing attachment/access guidance under the existing permission resolver. Not an attached-machine refusal notification, folder-trust API, fake trust decision, no-effects guarantee or clean-session bypass. Failures/capability state require their real evidence.',
    'review_handoff_returned':'Shared restricted native Review/ReviewMinimal/ReviewFix command captures actual Core trace/query-start and assistant output events. Session-keyed in-memory pending data -> next owning conversation query renders current-model handoff, emits/persists ordinary user/meta history through existing event consumers, and consumes pending state only after successful query return. Isolated command queries do not drain the parent; returned is not proof of verified findings or edits.',
    'review_handoff_interrupted':'Same native review capture, only for a started execution that actually returned an error, retains partial assistant text and its actual diagnostic. Next owning-session query receives a quoted historical report; no inferred cancellation/rollback, automatic retry, external review or authorization. Pending handoffs are process-local until normal conversation history records them, not a new durable job service.',
    'permission_ask':'Actual Core permission resolver Ask response in normal and pre-tool hook paths -> quoted factual event and source-selected non-dispatch guidance. Native CLI noninteractive deny/ask rules precede presets; no fake matched_ask_rule/decision_reason_type fields, dialog, auto-review verdict or approval. Ask itself does not prove a particular rule matched.',
    'context_capacity_reminder':'Core post-compaction pre-call message+system/tool overhead estimate and actual output reservation cross 85% of the configured native context window -> exact model-specific Codex reminder. Refreshes one meta message; numbers are estimates sampled before that reminder, not provider-measured remaining capacity or goal/account quota. No notes/history/new_context tools, item/window IDs, checkpoint persistence or compact completion is invented.',
    'agent_event_provenance':'Registered native ReadAgentEvents cursor/limit schema -> current-generation bound durable supervisor event_page, ordered metadata-only replayable reads. No journal/mailbox mutation, subscriber replacement, delivery acknowledgement, external notification drain, XML/nonce protocol, idle wait, process-liveness claim or authorization is inferred.',
    'usd_cost_accounting':'Core backend-instance CostTracker snapshot before each provider call -> model-selected estimated USD accounting, replacing its prior meta message. Uses actual recorded input/output/cache usage and registered/bundled prices; optional budget and signed remainder remain explicitly unavailable when not configured. Not provider billing, current price verification, durable session/goal accounting or spending-limit enforcement.',
    'goal_token_usage':'Core actual generation-fenced active GoalStore read before each provider call -> current model-selected goal guidance with recorded cumulative input/output tokens, configured goal execution budget and saturated remainder. Refreshed rather than appended; no attachment event, context-window capacity, output limit, provider/account quota or monetary budget is inferred.',
    'proactivity_header':'Actual typed native proactivity low/medium/high -> main dynamic Configured Initiative section, native General/Explore/Planner specialist assigned scopes, and exact-default main model refresh; current value is quoted, independent of outputStyle and permission mode.',
    'proactivity_level':'Same native proactivity preference selects exactly one low/medium/high collaboration rule, under actual task authorization and capabilities. No automatic commit/push/PR authorization, forced planning/approval UI, scope expansion or scheduler is created.',
    'proactivity_unset':'Actual current proactivity=None -> base-instruction collaboration preference, replacing a recognized stale configuration section during native rebuild/refresh. This states current absence, not a fabricated withdrawal event or revoked user authorization.',
    'shell_network_scope':'Actual Shell/Bash/PowerShell command:string schema -> parameter description, as a separate missing-purpose fallback alongside primary model command guidance. Existing native network policy stays authoritative; no per-command allowed_domains field, auto-mode grant, automatic retry or sandbox_violations producer is invented.',
    'memory_snapshot_freshness':'Actual loaded memory in shared recalled_memory_guidance -> same-record/source/scope supersession and bookkeeping provenance; Core exact-default refresh rebinds this component. No assertion of changed files, completed sync, invisible UI, deleted records or successful writes from mere omissions/failures.',
    'cross_session_held':'Actual peer ACK status held -> poem-remote Held -> shared CLI status adapter -> SendMessage result factual template. Bridge acceptance is Accepted; empty, timed-out, malformed or unknown UDS acknowledgements remain Unconfirmed, never Delivered. No automatic retry/release notification or permission-mode diagnosis. UDS parsing is verified on Windows without claiming a live Unix socket test.',
    'goal_objective_updated':'Native goal update <objective> only after successful GoalStore mutation -> actual current model, active-state event and stored native continuation JSON. Two Codex variants deduplicate for GPT; absent Claude/opencode purpose retains the native factual update/goal contract. Status, usage, budgets and selected capabilities are preserved; existing generation fencing rejects stale query completion. Paused/blocked edits do not resume; terminal goals and update budget flags are rejected. TUI cancels the superseded active query before submitting the returned follow-up.',
    'file_memory_content':'Actual enabled non-MemOS file-memory load_memory_section -> existing configured-root MemoryScanner + projection filter/dedup/50-entry limit, then source-family-selected factual template with actual source path and original content quoted once. Personal/nested/instruction/unverified-managed heading variants share one frame; no verified management, fresh synchronization, auto-save or InstructionsLoaded event is inferred. Original content is no longer double-wrapped in Markdown.',
    'feedback_draft':'Explicit poem feedback draft <description> and shared /feedback draft -> isolated no-tool request using the actual configured provider/model, supplied sanitized description and real version only. No main-session workspace instruction/environment/history injection, local queue/save, feedback submission, log/transcript collection or upstream OAuth/feedback UI.',
    'agent_wait_scope':'Actual CLI WaitAgent agent_id + timeout_ms integer 0..30000 (default 10000) -> bound current-generation durable supervisor terminal-state observation, short bounded snapshot intervals, native ToolExecutionControl cancellation/timeout and measured elapsed time. No mailbox subscription/replacement, output/message bodies, automatic notification, multi-ID/thread-tree wait, steered-input wakeup, worker cancellation or goal completion.',
    'agent_coordination_scope':'Actual CLI ListAgents empty-object declaration/execution -> current-generation original-conversation SessionAgentHandles durable supervisor snapshot, IDs/roles/status/parent/depth only. Includes terminal history; no prompts/output/mailbox bodies, process liveness, assignment, worker launch, messaging or permission grant.',
    'connector_search_scope':'Actual CLI ListConnectors optional query:string declaration/execution -> current context-allowed configured MCP declarations filtered by name/transport/observed-state keywords. No cloud/org registry or automatic startup; zero matches are scoped, not global unavailability.',
    'connector_selection_scope':'Same read-only native ListConnectors consumer -> exact server identifiers, configured disabled state and real controller snapshot/unknown values; independent advertised McpListTools/McpCall/authentication permissions, no UUID resolver, suggestion card or activation claim.',
    'plugin_recommendation':'Actual CLI SearchPlugins query:string tool -> fresh native local manifest discovery, up to 10 keyword-ranked metadata matches with source identity, session configured enablement and discovery diagnostic count. Standing relevant-result recommendation guidance, no cloud/org catalog, install card, activation, credentials, MCP startup or settings change.',
    'skill_discovery_scope':'Actual SearchSkills query:string declaration and current configured Skill catalog -> task-relevant discovery timing; native existing SkillRanker, enabled/model-invocable activated entries only, up to 10 metadata results with total_matches. No cloud/installable catalog, suggestion card, prompt-body injection, invocation or installation.',
    'session_resume':'Actual CLI query --resume after successful restoration/configuration plus TUI apply_restored_tui_session after bundle runtime application -> meta context with real current workspace. Source runner/machine variants become scoped continuation advice without asserting migration, crash, process liveness or missing files; ordinary queries/restoration inspection are excluded.',
    'interrupted_tool_result':'Core backfill_missing_tool_results only for actual unresolved turn tool IDs -> error ToolResult and matching ToolFinished event, bound to the actual request model/tool ID. Placeholder now preserves unverified execution/side effects rather than falsely claiming the call never ran; no invented restart cause or automatic retry.',
    'output_style_active':'Shared output_style_guidance -> recognized native setting passed as quoted output_style, used by main/specialist runtime and exact-default model refresh. Unknown/custom names remain excluded; no upstream turnReminder or UI visibility claim.',
    'question_context':'Shared recalled_memory_guidance -> only actual state:memory_loaded, relevance and evidence framing; main/Worker/Core refresh preserve the real loaded content without inventing a fresh recall, human request or persistence.',
    'clock_interpretation':'Actual CurrentTime empty-object native schema -> host UTC wall-clock and supplied event timestamp interpretation. No queued notification producer, server clock, fixed skew, latency measurement, receipt or scheduler is implied.',
    'document_preservation':'Actual Write content, Edit old_string/new_string or MultiEdit edits with file_path -> existing-content preservation, partial-read handling and observed stale-read recovery. Native schema/error path controls execution; no synthetic refusal, project_read/local_path/if_version or upstream retry/byte limit.',
    'task_tracking_advice':'Native TaskCreate subject/description or TaskUpdate taskId/status schema -> optional progress tracking advice in the declaration; actual state/verification controls completion, no synthetic inactivity event, task deletion or delegation authorization',
    'todo_tracking_advice':'Native TodoWrite complete todos/content/activeForm schema -> optional current-checklist upkeep; preserve actual unfinished work and native status contract, no elapsed-turn or reminder-delivery claim',
    'question_validation':'Actual AskUserQuestion options array minItems=2/maxItems=4 -> separate purpose fallback in adapt_tool; validation failures occur before question runtime delivery, no fabricated user decision',
    'agent_background_observation':'Current native Agent prompt/description schema -> conditional post-launch observation guidance; separate purpose fallback, not proof a launch or push event happened',
    'agent_background_metadata':'Same native Agent declaration -> actual task/agent/recipient distinction and evidence reporting; no assumed continuation routing, ID secrecy or automatic completion notification',
    'background_quiet_inspection':'Actual TaskOutput task_id/block/timeout schema -> conditional quiet-task diagnosis; no silence timer, inferred hang, automatic stop or wakeup scheduled',
    'attachment_ide_opened':'Native typed OpenedFileInIde -> JSON-quoted filename notice; all families use the sole supplied Claude factual template, no inferred task or permission',
    'attachment_ide_selection':'Native typed SelectedLinesInIde -> actual range, bounded selected content and JSON-quoted fields; no upstream escape/truncate JS or new instruction claim',
    'attachment_pdf_reference':'Native typed PdfReference -> actual path/page count/size reference; actual reader schema controls further reads, no fabricated page contents or model capability',
    'attachment_file_unchanged':'Native File attachment with actual file_unchanged tag -> prior-read observation and actual-context coverage condition; no new disk check',
    'attachment_read_coverage':'Native File attachment prelude -> actual supplied content/coverage contract; factual Claude-only purpose fallback, no new Read execution',
    'attachment_large_file':'Actual truncated native File attachment -> bounded range/coverage guidance; no fixed first-2000-lines claim, forced delegation or concealment',
    'configured_output_style':'CLI build_default_system_prompt actual recognized project.output_style -> model-scoped built-in presentation contract; no custom style loading by name',
    'output_style_learning':'Native output_style_guidance only for configured Learning; human exercise depends on actual user request, no automatic TODO or pause',
    'output_style_insights':'Native output_style_guidance only for configured Learning/Explanatory; conversation insights, no decorative protocol or source-file edits',
    'remote-review-help':'Native ultrareview --help/-h/help display before plan/remote launch in direct and CLI runtime entry paths; no model instruction, git initialization or billing approval',
    'insights_summary_at_a_glance':'insights::render_user_summary deterministic display layout -> actual optional AtAGlance fields; no model/system injection, JS evaluation or source wrappers in user output',
    'insights_report_delivery':'insights::render_user_summary uses actual local report URL or caller-provided link with factual labels. Native generation saves locally; USER_TYPE does not trigger the removed hardcoded upstream publisher or a remote-host lookup during rendering.',
    'session_harness':'Native CLI main prompt, all six built-in specialist prefixes, Core exact-default model refresh and AgentWorker system message; independent source budget for identity, permission/hook/relay provenance, native reminder interpretation, external-content trust, actual reply context, task-resource boundary and temporary files under real authorized locations. No allocated scratchpad, isolation or permission exemption is inferred. Native coordinator queues become JSON-quoted meta relay messages with explicit native_coordinator source and direct_human_message=false in Worker and CLI/TUI attachment events; no Slack/project human-verification backend is implied. Reminder tags cannot authenticate themselves or create consent; irrelevant advisory context may be ignored while actual host rules remain enforced. Standard/lean alternatives remain exclusive',
    'background_session':'Native run_in_background launch fact -> CLI AgentLaunch operation or TaskAgentRuntime provider boundary; actual request-model source, workspace/temp/isolation guidance without upstream job directory or cleanup claims',
    'background_reporting':'Same native background Agent boundary -> caller-facing verified results and blockers; native task lifecycle, no FleetView result:/needs input:/failed: classifier protocol or automatic delegation',
    'desktop_access':'Canonical mcp__computer-use__request_access with apps:string[] and reason:string -> native app permission and desktop workflow guidance, actual advertised tool inventory, grant tiers, screenshots and links; unavailability applies only to actual results, no enable/link API or guessed session state',
    'chrome_computer':'Canonical mcp__poemai-in-chrome__computer declaration with actual action string enum -> model-bound browser guidance; other MCP tools and desktop Computer Use remain separate',
    'chrome_computer_action':'Same canonical schema -> action property description only; actual enum is quoted and keys/types/validation preserved, with native restoration on model refresh',
    'chrome_navigate':'Canonical mcp__poemai-in-chrome__navigate with actual url:string -> actual tool inventory, browser task preparation, scoped frontend verification, observed context/tab selection and task-owned cleanup, without assuming implicit create/close/batch support',
    'memory_select':'Native MemOS filter_unrelated in cube update/scheduler -> explicit SideQueryProvider operation -> actual provider/model source; retains indexed relevant_memories, filtered_count/reasoning and native failure behavior, without memory-extraction guidance',
    'memory_file_select':'Native find_relevant_memories -> explicit SideQueryProvider operation; keeps existing filename whitelist, already-surfaced exclusion and five-file cap; model-capable adapters bind the same relevance source while custom providers retain their implementation',
    'simplify':'Native poem simplify and shared /simplify -> Core OperationProvider -> actual request-model selection with Agent-present fact; real four-angle review and scoped cleanup under native capabilities/permissions, no fabricated concurrent jobs',
    'simplify_inline':'Same native simplify operation when final advertised tools exclude Agent; mutually exclusive inline review of all four cleanup angles, without claiming a fan-out',
    'agent_hook':'Default NativePromptHookRuntime Agent branch -> isolated RealCoreBackend with actual policy-filtered Read/Grep/Glob and terminal strict StructuredOutput; existing configured/live permission resolver, no recursive hooks, GoalStore, shell or remote transcript path',
    'terminal_structured_return':'Native Agent hook only, after actual strict terminal HookVerdictTool registration/capability filtering; role:agent-hook + tool:StructuredOutput + state:terminal_structured_result bind schema-validated return guidance. Ordinary generic StructuredOutput availability is insufficient; no Workflow script engine or arbitrary-tool role is created.',
    'hook_transcript_omitted':'NativePromptHookRuntime estimates the complete serialized input/system plus native output reserve for the actual model; removes oldest supplied public records, regenerates interpolated arguments, and binds the observed removal count only when greater than zero',
    'hook_stopped':'Core query-lifecycle HookExecutionResult.prevent_continuation -> actual-model meta observation with native hook name/reason; absent flag never inferred from message text',
    'hook_stop_blocked':'Core normal end_turn Stop HookExecutionResult.allow=false -> hook_blocked/Finished and actual-model failure observation; supports native Prompt/Agent/HTTP/Command result types without claiming a command ran',
    'hook_evaluate':'Default CLI NativePromptHookRuntime -> actual configured provider model and no-tools JSON ok/reason boundary; native action/submit event payload, custom/TUI runtime overrides preserved',
    'hook_evaluate_stop':'Same model evaluator for an actual Stop/SubagentStop event; Core normal end_turn now dispatches Stop with last assistant text, not a complete transcript; native blocked result terminates with hook_blocked, without upstream auto-clear or retry semantics',
    'agent_web_reading':'Native built-in web-fetch specialist -> actual child model/workspace prefix and Core request-model refresh; native WebFetch-only child capability intersection',
    'agent_web_usage':'Native web-fetch AgentDefinition.when_to_use -> existing advertised agent listing/description; no delegation permission exemption or promised follow-up handle',
    'web_extract':'Both WebFetch text-processing subqueries bind actual provider.model(), primary-family role and compatible untrusted-content source through the unified ModelProvider protocol',
    'fork_directive':'Native typed is_fork launch -> CLI OperationProvider or native foreground/background provider boundary -> current request-model guidance; retained parent history unchanged',
    'fork_workspace':'Same actual fork consumer; inherited path freshness and known-root translation without claiming unsupported worktree allocation or independent files',
    'compact_no_tools':'Core request_compact_summary_scoped binds the actual provider model for both old-prefix and recent-segment summaries; empty tool declarations and existing public sectioned-text output contract',
    'agent_guide_scope':'Native built-in poem-code-guide main/child role, bounded to the current application and actual available tools',
    'agent_guide':'Native guide prefix rebuilt for the actual child model/workspace and refreshed at the Core request-model boundary; explicit custom/fork prompts preserved',
    'guide_onboarding':'Native built-in poem-code-guide prefix and exact-prefix model refresh -> requested onboarding draft, role clarification and factual setup checklist within the existing read-only role. Seven upstream resources share five native topics; no transcript scan, statistics, file write, marketplace card, share-link service, plugin install or writing-profile save is inferred.',
    'guide_plugins':'Same native read-only guide -> actual poem plugin inspect/validate/package and PVIX file collector, scoped handoff/repository visibility/publication/execution-trust advice. Nine resources become seven deduplicated topics; no account-plan UI, PublishPlugin shelf, secret scanner, organization review service or --trust-plugin evaluator is implied. Native package collector exclusions are described exactly; .gitignore and node_modules filtering are not promised.',
    'usage_explain':'Explicit native poem usage explain and shared /usage explain -> existing restricted diagnostic provider/Core boundary, actual-model binding and workspace-local JSONL input/output snapshot. Bare usage remains deterministic. Recognizes native usage rows and legacy assistant.message.usage; no component allocation, distinct-request count, cache weights, subscription quota or account billing is inferred.',
    'doctor_usage_evidence':'Native read-only Doctor operation only -> real supplied usage evidence or explicit unknown seven-day/lifetime fields. No automatic edits or execution of harvested row text, and local aggregate totals are not recast as upstream flagged rows.',
    'skill_authoring':'Actual init --setup and init-verifiers only -> native project Skill workflow capture/upkeep under operation:skill_authoring. No automatically supplied full session, feedback-save event, broad tool grant or global Skill write; ordinary init stays excluded.',
    'brief_toggle':'Native /brief boolean transition -> deterministic notice rendered from the actual new state, under existing entitlement/Kairos behavior. It neither hides output nor adds/removes SendUserMessage.',
    'brief_communication':'Actual is_brief_only main prompt and native assistant specialist suffix -> concise substantive delivery through real supported channels. Core exact-default main refresh rebinds the known Brief Mode block; no upstream hidden-output renderer or remote acknowledgement is claimed.',
    'agent_guide_docs':'Guide uses local build/source/schema evidence first; archived upstream documentation is scoped PromptReference data, not native feature proof',
    'agent_guide_proxy':'Guide diagnoses observed native provider/proxy configuration only; no assumed relay endpoint, tenant state or network bypass',
    'agent_statusline':'Native statusline-setup role binds real settings paths, configured shell and StatusLineCommandInput field shape; preparation is not save/helper/UI success',
    'git_commit':'Native poem commit -> read-only Git preparation -> restricted PromptOperation::Git publish=false -> source selection at actual provider request model; no push/PR scope',
    'git_publish':'Native poem commit-push-pr -> local Git observations and explicit not_requested PR discovery -> restricted PromptOperation::Git publish=true -> actual provider-request model; no merge auto-grant',
    'git_pr_content':'PR content component of the explicit native publish workflow, not a second independent PR request or an unimplemented standalone command',
    'git_snapshot':'Actual command preparation status/staged/unstaged/history/branch/comparison observations, JSON-quoted as data; no conversation-start/live/default-remote claim',
    'git_stash':'Scoped Git workflows only; no automatic stash/WIP strategy or shared-stack ownership assumption; native permissions remain authoritative',

    'mcp_resource_empty':'Native ReadMcpResourceTool provider empty typed contents -> NativeEmptyMcpResource -> Core actual-model meta event and ToolFinished history; not parsed from result text',
    'document_copy_provenance':'Actual native Read file_path/offset/limit declaration -> source/copy distinction, partial reads and supported authorized target edits. No automatic assertion of read-only snapshot ownership or remote synchronization.',
    'mcp_connecting':'CLI default main prompt -> actual non-cancelled workspace controller startup_requests (including live child owners), filtered configured/enabled/allowed names -> bounded quoted initialization snapshot; no startup, wait, future delivery or completion is inferred.',
    'mcp_failed_summary':'CLI default main prompt assembly -> current controller diagnostics for configured allowed failed/startup_timed_out servers -> actual configured-model source, bounded snapshot records',
    'mcp_failed_guidance':'Same native MCP failure snapshot consumer; snapshot is not a live probe, new permission or proof of permanent unavailability',
    'mcp_retry_guidance':'Same native snapshot consumer; actual McpListTools/McpCall on-demand paths, no ToolSearch reconnect or fixed retry timer',

    'hook_result':'Core native HookExecutionResult from actual PostToolUse/PostToolUseFailure -> hook_result_messages with actual model, tool ID, phase, allow flag and reason; no human authorization or command-success inference',
    'tool_output_truncated':'Core successful-result byte prefix or typed MCP model projection -> native units/omissions/tool ID -> model-specific reminder and QueryEvent history; Read/MCP gates, no assumed retrieval API',
    'output_limit_recovery':'Core native MaxTokens stop or ApiError::MaxOutputTokens -> bounded RecoveryManager continuation; actual model and retained current public-text observation, not context/turn/USD budget',
    'plan_exit_result':'poem-tools ExitPlanMode native I/O + registry dispatch authorization -> typed NativePlanReference -> Core meta event; not human/whole-plan approval or observed mode transition',
    'plan_reference':'poem-tools actual plan read/save/input observation -> bounded Core native_plan_observed data and history/event delivery',
    "compact_reference_restore": "poem-core compact_references + context_authority::transform preserve lost/changed records across local/model compaction; RealCoreBackend binds actual ModelRequest guidance before pre-flight/provider/retries; no body replay or setup execution",
    "stuck_assist": "poem-cli diagnostic_assist + tasks.rs read-only existing registry/disk observations; optional explicitly selected safe session; no migration, kill or external report",
    "background_launch": "poem-tools native Bash/PowerShell launch metadata -> core background_started event; pull delivery and actual launched-shell variant, not tool-text inference",
    "lsp_diagnostics": "poem-lsp native JSON-RPC notification -> LSP provider typed metadata -> poem-core real_loop event at actual destination model; no result-text inference",
    "doctor_assist": "poem-cli/src/diagnostic_assist.rs:explicit doctor --assist -> observed native checks, readonly tools and actual model binding",
    "debug_assist": "poem-cli/src/diagnostic_assist.rs:debug issue -> actual process logger state/path, no implicit activation or invented history",
    "prompt_audit": "poem-cli/src/diagnostic_assist.rs:doctor --prompt-audit -> prompt-only workspace scope, actual loader evidence and readonly proposals",
    "config_guide": "poem-cli/src/config_assist.rs:config explain/assist actual native build facts -> Configure provider operation",
    "config_locations": "poem-cli/src/config_assist.rs:actual user/project/local resolver paths, loaded sources and native schema",
    "config_update": "poem-cli/src/config_assist.rs:explicit config assist -> native tools/permissions -> settings reload and validation",
    "config_hook_verify": "poem-cli/src/prompt_operation.rs:Configure writable scope; hook-only recipe with native parser and real event evidence",
    "review_low_evidence": "poem-cli/src/prompt_operation.rs:exact native low review depth; hunk evidence component",
    "review_low_coverage": "poem-cli/src/prompt_operation.rs:exact native low review depth; real coverage without finding quota",
    "review_recall_coverage": "poem-cli/src/prompt_operation.rs:exact native xhigh/max depth; independent mechanism coverage",
    "review_focus": "poem-cli/src/prompt_operation.rs:exact named medium precision/high recall supplement; mutually exclusive variants",
    "review_verdict_definitions": "poem-cli/src/prompt_operation.rs:actual evidence classification; no verifier execution claim",
    "review_recall_evidence": "poem-cli/src/prompt_operation.rs:actual high/xhigh/max recall review state; plausible is investigation, not proof",
    "review_inline": "poem-cli/src/prompt_operation.rs:actual request.tools lacks Agent -> native inline review",
    "review_inline_sweep": "poem-cli/src/prompt_operation.rs:default review gap scan when actual Agent unavailable",
    "review_depth": "poem-cli/src/prompt_operation.rs:explicit native customReasoningEffort then request effort -> one low/medium_high/xhigh workflow variant; numeric/unknown uses standard review, not a wire-budget claim",
    "review_output": "poem-cli/src/prompt_operation.rs:Review native Markdown mapping of file/line/summary/failure scenario; no ReportFindings dispatch",
    "review_fix": "poem-cli/src/review.rs explicit --fix -> PromptOperation::ReviewFix at the actual provider model boundary; scoped local fixes under existing tool permissions, ordinary review remains read-only",
    "review_command_contract": "poem-cli/src/prompt_operation.rs:actual Review/ReviewMinimal/ReviewFix provider boundary; native --minimal/--fix, configured/request effort and target scope without upstream publication or persistent quota flags",
    "mcp_discovery_recheck": "poem-agent/src/builtin_prompt_catalog.rs:actual McpListTools server:string schema; provider metadata discovery under the native lifecycle, no forced refresh, added/removed diff or assumed reconnect",
    "memory_recall_contract": "poem-cli/src/runtime.rs only after file or persistent memory content is loaded; shared recalled_memory_guidance preserves primary retrieval source plus missing-slot Claude contract, and Core refresh rebinds recognized guidance without a new retrieval or write",
    "file_memory_index": "poem-cli/src/agent_authoring.rs:actual configured file-based agent memory in the TUI wizard; personal/team/combined source variants share one deduplicated pointer rule bound to the selected model and actual entrypoint path. No assumed team subdirectory/service, synchronization, directory creation or successful write.",
    "file_memory_operations": "poem-cli/src/agent_authoring.rs:configured native file-memory workflow in the TUI wizard; real index, selected model, actual Read/Edit/Write capabilities and persistence results; no upstream store/cursor/version API or automatic shared publication",
    "file_memory_capacity": "poem-cli/src/agent_authoring.rs:actual entrypoint truncation at native 200-line/25000-byte reader limits; measured lines/bytes and real path, no invented write or automatic rewrite",
    "verifier_setup": "poem-cli/src/init_verifiers.rs -> PromptOperation::InitVerifiers after final model routing; task-specific CLI/TUI/browser/server/library and outcome-authoring guidance, actual advertised tools, native skill files without automatic workflow installation or execution",
    "init_setup": "poem-cli/src/init.rs:explicit poem init --setup -> Init operation at actual provider model; real config paths/schema",
    "review_scope": "poem-cli/src/prompt_operation.rs:Review target and verified git-ref gathering",
    "review_sweep": "poem-cli/src/prompt_operation.rs:Review final gap scan with actual tools and evidence",
    "review_scan": "poem-cli/src/prompt_operation.rs:Review provider boundary; actual final request model",
    "review_verify": "poem-cli/src/prompt_operation.rs:Review evidence validation; inline unless authorized Agent available",
    "review_conventions": "poem-cli/src/prompt_operation.rs:Review applicable native instruction rules",
    "memory_extract": "poem-cli: memos_reader_factory Provider.query; memory extraction; reader/image/media fine/multimodal/tool-trajectory pipeline model consumers",
    "memory_consolidate": "poem-cli/src/memos_tree_runtime.rs:organizer Provider query/query_batch; ModelLlm.generate_text_batch_for_operation. GPT v2 also consumes the Codex ad-hoc note extension as conditional supplied-record/provenance guidance, without treating notes as executable authority or deleting note files.",
    "hook_feedback": "poem-core/src/real_loop.rs:actual pre-hook deny and native post-hook outcomes/additional context; no human attribution",
    "hook_context": "poem-core/src/real_loop.rs:hook_result_messages preserves PostToolUse/PostToolUseFailure returned contexts and actual hook name",
    "hook_blocked": "poem-core/src/real_loop.rs:pre HookPermissionDecision::Deny or post native HookExecutionResult allow=false with actual name/reason; a post notice does not undo an already executed tool",
    "query_suggestion": "poem-app-server/src/http_memory_api.rs:suggestion generation -> RuntimeMemoryModel -> ModelLlm.generate_for_operation",
    "dream_reconcile": "poem-app-server/src/http_dream.rs:generate_json -> RuntimeMemoryModel -> ModelLlm.generate_for_operation",
    "file_read_notice": "poem-core/src/real_loop.rs:successful Read metadata -> append_host_read_notice",
    "agent_reporting": "Native default Worker and built-in general-purpose prefixes -> actual public final result; exact literal/JSON only when the caller requests it. Script/subagent upstream variants share one rule without claiming a workflow parser, hidden message channel or human authority.",
    "agent_batch_scope": "Native Agent declaration under actual prompt/description launch schema -> proportional independent task scopes, actual verification and observed handles/results. No automatic delegation, fixed worker quota, /batch command, worktree isolation, plan transition or PR landing protocol.",
    "skill_execution_scope": "Native Skill declaration under actual skill:string schema -> preserve observed Skill/hook/policy refusal and existing authority. No raw-substring push filter is installed, ordinary push auto-allow or rewritten-command bypass is implied.",
    "goal_definition": "poem-core/src/real_loop.rs:actual active GoalStore after begin_turn and final model selection; preserve objective, measurable evidence and native status controls, without ProposeGoal dialog or replacement lifecycle",
    "scheduled_invocation_provenance": "poem-tools/src/additional_tools.rs:cron_notification_for_model from actual desktop/stdio scheduled-origin adapters and explicit lead-fire sink application. Bind native queue mode/priority/is_meta/workload as the actual header; current destination model selects the missing purpose with Claude fallback. No account identity, authenticated author, human absence, absence of later user input or new consent is inferred.",
    "session_context": "poem-cli/src/runtime.rs:default system-prompt Environment section. Selected model consumes provenance before actual Rust cwd/model/platform/host-date/directory/resource/interpreter fields and native policies. Generic models use the extracted opencode SystemPrompt.environment section; GPT/Claude retain family/missing-purpose precedence. Exact native section refresh reselects guidance while preserving the assembled environment snapshot. No upstream provider/API identity, Git state, account context, changed flag, reread reason or revision is invented; custom-prompt bypass remains separate.",
    "hook_stop_scope": "poem-core/src/real_loop.rs:query_lifecycle_hook_messages only with actual phase Stop and allow=false. Actual hook_name/hook_reason bind returned blocking feedback; meta observation reaches query events and persisted consumers. Native termination remains hook_blocked plus Finished; this is not a GoalStore condition, automatic continuation or auto-clear lifecycle.",
    "context_checkpoint": "poem-core/src/compact_summarize.rs:compact_prompt_for_model",
    "compact_recent": "poem-cli/src/compact.rs:--recent; scoped recent summary",
    "coordinator": "Coordinator::get_system_prompt_for_model -> native CLI coordinator role and Core recognized-default model refresh; primary family guidance with native configuration/lifecycle contract",
    "coordinator_peers": "Same actual coordinator role -> missing-slot Claude peer provenance/routing guidance; no assumed peer directory, installed transport, automatic reply or new authorization",
    "queued_notifications": "poem-agent/src/builtin_prompts.rs:notification_batch_notice after actual AgentWorker inbox drain or CLI/TUI native thread-attachment batch. Actual destination model selects source with Claude fallback; bind observed count and native queue source, then retain each body in its existing quoted-JSON relay. No remaining count, human identity, external timestamp order or read acknowledgement is inferred. Empty batches create no notice; legacy no-model attachment API retains its original event contract.",
    "chrome_connection_failure": "poem-core/src/real_loop.rs:append_host_mcp_failure_notice only after an actual declared canonical native Chrome tool returns is_error or execution Err. Current model selects guidance with Claude fallback; bind actual tool name, preserve the accompanying result and emit native meta provenance into both model input and query events. Equivalent local/remote reminders deduplicate. Failure alone does not establish disconnect, account state, remote sleep, an installation URL or repair success; other MCP providers do not receive Chrome-specific guidance.",
    "file_availability_failure": "poem-core/src/real_loop.rs:append_host_read_failure_notice only after a declared native Read request returns is_error or execution Err. Bind actual tool identity and preserve its result, including validation/access/read failures. Current model selects missing-purpose guidance with Claude fallback; meta observation reaches model requests and query events. No attachment count, fetch/save failure, staged-copy state, disk exhaustion, fixed filename limit or restored file is invented. Still-copying resources remain on-demand workflows with native Read/TaskOutput companions; this project has no matching staged-transfer progress emitter.",
    "mcp_failure_interpretation": "Same native Core failure boundary for declared McpCall/McpListTools/mcp__ tools. Native mcp_config_to_server_config reserves built-in Chrome names rather than the upstream reserved-address policy. Interpret only a reservation explicitly reported by the actual error; do not fabricate refused server lists or reclassify generic errors. Success and ordinary non-MCP tools receive no notice; no automatic configuration change or replay occurs.",
    "notification_relevance_scope": "Native SendUserMessage/Brief schema with actual message:string and status:string -> missing-purpose notification relevance and attention advice, independently selected from primary tool description. Honor actual result/format limits and user preferences; no fixed upstream 200-character cap, terminal-presence detection, event arrival, mobile push backend, Monitor subscription or external-recipient authorization is asserted.",
    "worktree_context": "Native EnterWorktree returns worktreePath and originalWorkingDirectory on successful creation/reuse; Core binds both actual strings after success and appends missing-purpose worktree context to the same model/history meta event. No worker allocation, universal side-effect isolation or automatic cleanup is claimed.",
    "agent_type_selection": "builtin_prompt_catalog::adapt_tool selects missing-purpose Agent type/context guidance only with actual native subagent_type:string and prompt:string fields. This is conditional usage guidance, not a fabricated user mention or delegation event.",
    "skill_catalog_scope": "Native nonempty filtered Skill-name snapshot at default prompt assembly -> source-family-selected catalog guidance. Names are not full instructions, permissions, installation or execution proof. Exact native section refresh reselects guidance on model change while preserving loaded names.",
    "mcp_catalog_scope": "Native nonempty enabled configured MCP-name snapshot and separately available connected-provider instructions at default prompt assembly -> source-family-selected catalog guidance. No configured-to-connected inference or upstream permission algorithm is imported. Exact native section refresh preserves server data and reselects model-family guidance.",
    "visualization_reference_scope": "Native PromptReference id/query string schema -> task-relevant visualization workflow and exact companion lookup. Does not install a Skill, auto-read every page or invent upstream palette/validator files or trusted connectors.",
    "chart_creation_scope": "Native Write file_path/content string schema -> requested chart source/artifact creation guidance with actual read data/fields/units/omissions and separate rendering verification. Does not emulate Easel, automatically chart metrics or promise live display/upload.",
    "artifact_intake_scope": "Native AskUserQuestion questions array -> task-scoped essential intake under existing answers/preferences and actual question/preview schema. No mandatory repeated intake, Visualizer form, fixed six-question limit or invented answer/approval.",
    "side_question": "Native /btw -> independent session and empty allowed-tool intersection -> SideQuestion OperationProvider at actual routed-model boundary. Requires actual empty request.tools before selecting no-tool role fragments. Parent history remains bounded reference; no main-worker liveness, cloud/lightweight spawn or You should know UI is asserted.",
    "review_publication_scope": "Native ToolSearch query schema -> actual GitHub/GitLab review publication discovery and preparation under explicit user scope. No /review --comment implementation, installed comment backend or automatic post is claimed.",
    "context_audit": "poem-cli/src/context.rs: actual nonempty persisted-effective-history /context audit -> model-selected context/counting explanation. GPT uses scoped Codex get_context_remaining intent, Claude and missing generic purpose use Claude counting guidance. Uses positive api.context_window then the same engine environment/model fallback; output max_tokens is separate. Does not expose an exact current provider tokens_left or invoke a counting endpoint.",
    "mcp_status_scope": "Actual native McpListTools server:string object schema -> source-selected error/status interpretation. No upstream error_code enum, account login state, approval status or reconnect success is inferred.",
    "configuration_migration_scope": "Native config explain/assist operation:config_guide -> task-scoped foreign configuration inventory/mapping guidance. Read-only versus requested writes remains native; no automatic import result, foreign command, secret migration or installed backend is invented.",
    "permission_proposal_scope": "Same native configuration boundary -> explicitly requested transcript-based permission proposal using actual authorized files and native rule semantics. No automatic cross-project scan, read-only inference from a name, blanket wildcard grant or policy bypass is implied.",
    "read_path_identity_scope": "Actual native Read file_path:string object schema -> path/repository identity and copied-path interpretation. Does not implement SDK read_file anchor/as_written/within or claim their file-ledger/refusal rules are native.",
    "peer_identity_scope": "Actual native SendMessage to/summary/plain-text-message schema -> peer display-name versus address/authorization guidance. Does not install an incoming envelope parser or guarantee upstream Unicode normalization, sender authenticity, delivery or consent.",
    "agent_workflow_scope": "Actual native Agent prompt:string object declaration -> dependency/parallelism/evidence guidance for authorized delegation. Existing adapted workflow text and exact companion IDs now have a declaration consumer; no Workflow JS, pipeline engine, deterministic replay, automatic model override or delegation grant is implemented.",
    "app_runtime_scope": "Actual native Shell/Bash/PowerShell command:string object declaration -> task-scoped real application launch, readiness, representative interaction and owned-resource observation. No automatic /run command, driver generation, dependency installation or unsupported UI backend is implied.",
    "task_output_observation_scope": "Actual TaskOutput task_id:string/block:boolean/timeout:number object schema -> immediate or bounded per-task output observation guidance, including output trust and membership-snapshot limits. No get_task_output control RPC, fixed 8-KiB tail or background_tasks_changed emitter is installed.",
    "mcp_resource_read_scope": "Actual McpReadResource/ReadMcpResourceTool uri:string object schema -> resource/HTML trust and native read-versus-render guidance; same semantic gate across native aliases. Does not implement upstream mcp_read_resource_v1 control RPC, viewer sandbox, SDK exclusion or cloud delivery lanes.",
    "background_status_scope": "Actual PromptProtocol protocol/profile/card schema -> background status presentation guidance; explicit status_card profile=background validates and projects supplied classifier output with three source-attributed references. Does not run a transcript classifier, verify liveness/completion, notify or mutate task/goal/session state.",
    "project_status_scope": "Actual PromptProtocol protocol/profile/card schema -> project status presentation guidance; explicit status_card profile=project validates five-state output and projects attention fields with two source-attributed references. Suggested replies are data, never submitted consent; no project-card backend or notification delivery is claimed.",
    "execution_location_scope": "Actual Shell/Bash/PowerShell command:string object schema -> conditional execution-location and checkout-identity guidance. No attached machine, synchronization or fixed primary copy is asserted.",
    "git_credential_scope": "Actual native command schema -> scoped Git credential/backend interpretation without assuming an authentication state, copying secrets or bypassing a denial.",
    "branch_transfer_scope": "Actual native command schema -> user-requested cross-checkout Git transfer review using verified repository/revision/diff evidence and existing authorization. No remote transport, automatic integration or synchronization is implemented by prose.",
    "pr_collaboration_scope": "Native ToolSearch query schema -> requested PR notification and ownership coordination guidance; actual service schemas, authorization and results required. No Slack delivery, Steward labels, liveness, worker stop or archive backend is created.",
    "security_review_scope": "Actual PromptProtocol protocol/payload schema -> explicit upstream security-monitor verdict conversion guidance. block XML or existing JSON labels remain advisory: block=no/allow/low never grants permission. Does not install the upstream classifier/BLOCK policy or require another approval for already authorized work.",
    "device_execution_scope": "Native ToolSearch query schema -> actual registry/backend availability and denied/pending-route interpretation. A name/path or missing tool does not establish remote attachment, cloud mode, forwarding state, future arrival or authorization to bypass a denial.",
    "design_system_read_scope": "Native Read file_path schema -> task-relevant available README/token/component reads with real returned paths. A listing is not a prefetched file event, arbitrary asset URL is not authorized, and no Artifact-specific font/canvas API or forced parallel-read lifecycle is invented.",
    "artifact_runtime_scope": "Native Write file_path/content schema -> requested artifact runtime/verification scope. File creation grants no viewer/connector capability, publication or runtime pin; actual authorized functional checks remain separate from render/source output and avoid redundant loops.",
    "connector_invocation_scope": "Native routed McpCall server/name strings and arguments object -> four independent connector naming/discovery/schema/host-boundary purposes. Native metadata/results are authoritative; no host: naming, viewer manifest, automatic page access or safe write-probe is invented.",
    "design_service_discovery": "Native ToolSearch query -> actual requested design-service/sync tool discovery and backend-specific read/plan/write guidance. No ClaudeDesign/DesignSync backend, login, operation names, tokens, upload limits or automatic asset index is created.",
    "background_monitor_scope": "Native Shell/Bash/PowerShell object with command:string and run_in_background:boolean -> background observation and WebSocket client boundary guidance. Actual task handle and TaskOutput retrieve output; no Monitor ws schema, stdout-to-chat delivery, automatic reconnect/rate limiter or durable watcher is fabricated.",
    "pr_observation_scope": "Native CronCreate/ScheduleCron verified cron/prompt creation schema -> explicitly authorized PR snapshot observation and real scheduler lifecycle. Existing job identity, cadence, stopping conditions and actual provider results govern; no SubscribePR webhook API, idempotent upsert, offline wakeup or permission dialog is claimed.",
    "artifact_update_scope": "Native Edit file_path/old_string/new_string schema -> read-current-file and exact-match local update guidance. Remote version/read/update requires an actual connector contract; local edit does not imply same-URL publication, merged conflict or remote duplication.",
    "team_shutdown_scope": "Native TeamDelete object schema -> conditional shutdown/cleanup guidance, structured SendMessage request/response correlation when advertised, actual active-member refusal and success:false semantics. No mandatory final-response hold, process termination or verified worktree cleanup claim.",
    "team_plan_review_scope": "Native SendMessage structured plan_approval_response schema with request_id:string/approve:boolean -> conditional actual review coordination. No fabricated submission, pending request, approval or enforcement state; peer review never grants native permissions.",
    "agent_recovery_scope": "Native SendMessage plain-text union/to/summary -> authorized verified-recipient follow-up and actual queued/resumed/failed result interpretation. Runtime capability and state remain authoritative; no container-restart event, universal resume support or completion claim.",
    "background_stop_interpretation": "Core native TaskStop successful JSON result supplies actual task_id/task_type to native_task_stop_completed model/history notice. Failed execution produces no completed-stop notice. A stop does not prove memory pressure, command failure, rollback, reusable agent slots or descendant cleanup.",
    "agent_delegation_brief": "builtin_prompt_catalog::adapt_tool only for current native Agent launch schema in standard guidance; missing-slot Claude task briefing without fictional examples or automatic delegation",
    "agent_fork_selection": "Same Agent declaration -> native feature description and observed launch behavior; not a schema-derived assertion that fork is enabled",
    "fork_consent": "builtin_prompts::fork_guidance from actual native is_fork launch only; carried context remains partial historical evidence and never a new permission token",
    "approval_policy": "poem-core/src/real_loop.rs:built-in prompt and actual permission policy",
    "permission_denied": "poem-core/src/real_loop.rs:actual PermissionBehavior::Deny",
    "sandbox_failure": "poem-core/src/real_loop.rs:actual sandbox_response.allow=false",
    "mode_exited": "poem-core/src/real_loop.rs:successful ExitPlanMode",
    "worktree": "poem-core/src/real_loop.rs:successful EnterWorktree",
    "task_completed": "poem-core/src/real_loop.rs:terminal TaskOutput result",
    "timer_wakeup": "Native hosts: poem-cli/src/tui_app.rs, poem-gui/src/cron_runtime.rs and poem-app-server/src/server.rs. GUI and stdio share poem-gui-core/src/cron.rs NativeCronQueue. Real idle loops reserve their native query lease; TUI additionally respects drafts, inputs and dialogs. GUI polls initialized inactive-session memory jobs and preserves current session selection. Stdio polls only while its input connection is alive, gives inbound RPC/control traffic priority and retains the accepted session workspace, model/system/MCP overrides with original images removed. Scheduled queries restore actual session history, use native meta provenance and select model policy after real configuration restoration; the ordinary permission callback remains active. Stdio scheduled_task_fire and session/scheduledResult are outbound notifications with real session IDs, never fabricated client request IDs; result delivery is not a client acknowledgement. EOF/shutdown cancels owned queries and drops the scheduler lock. Memory firing progress survives core replacement; workspace durable jobs require the native owner lock. Missed one-shots ask for confirmation and say only that they were overdue when loaded, without inferring process downtime. GUI persists its canonical system message; TUI appends UI/history and stdio includes its system event in scheduled history. Errors do not automatically replay executed work. Teammate delivery, uninitialized/offline sessions, HTTP product-memory scheduler conversion and cross-process durable delivery acknowledgements remain incomplete. The standalone apply_cron_fire_application API still requires an injected sink.",
    "schedule_scope": "adapt_tool standard CronCreate/ScheduleCron under actual native_schema:scheduled_prompt; loop-file variants become one deduplicated stored-scope authoring rule, not a live tick or file-state assertion",
    "schedule_workflow": "Same actual CronCreate/ScheduleCron native schema -> interval interpretation, separately authorized first run, scheduling destination/lifetime, event dependency and follow-up decision. Eight upstream Skills become six deduplicated authoring topics. Native create reads/writes the actual workspace and memory tasks share its real session scope. Desktop hosts and live stdio app-server consume scheduled native meta input, including initialized inactive GUI-session memory jobs. Stdio retains the accepted query profile and sends scheduled result notifications without invented RPC IDs. GUI scheduling preserves current selection. Teammate, uninitialized/offline sessions and HTTP product-memory scheduler conversion remain incomplete; durable jobs remain workspace-owner scoped. No /loop command implementation, Monitor, ScheduleWakeup, sentinel expansion or cloud service is implied.",
    "schedule_cadence": "adapt_tool standard CronCreate/ScheduleCron under actual native cron schema; no delaySeconds, fixed cache TTL/clamp, automatic rearm or verified scheduler start",
    "schedule_observation": "adapt_tool standard CronCreate/ScheduleCron prompt authoring; actual task-result lifecycle and change-only observation rules without Monitor/noop/terminal-collapse protocol",
    "schedule_rationale": "adapt_tool standard CronCreate/ScheduleCron authoring; explain user-requested cadence without adding unsupported reason/telemetry fields",
    "browser_workflow": "PromptProtocol.prepare_prompt:explicit selected resource + real browser capability + event gates",
    "artifact_workflow": "PromptProtocol.prepare_prompt:explicit selected resource + real document capability + event gates",
    "powershell_compatibility": "poem-agent/src/builtin_prompt_catalog.rs:actual PowerShell command:string declaration; retain the model-family shell source and fill conditional edition guidance from Claude, without asserting an observed version or probing/changing executors",
    "windows_sandbox_diagnostic": "poem-cli/src/prompt_operation.rs:actual Windows Doctor/Debug/Stuck operation; missing-purpose Claude guidance alongside the primary diagnostic source, deduplicated equivalent topics; PromptAudit/non-Windows/ordinary requests excluded, no upstream sandbox state, repair, retry or permission inferred",
    "question_preview": "poem-agent/src/builtin_prompt_catalog.rs:actual AskUserQuestion nested preview:string schema and native field description; ConfiguredAskUserQuestionTool exposes its actual HTML-fragment validator contract, no renderer or submitted-answer assumption",
    "tool_discovery": "adapt_tool standard ToolSearch declaration under its actual query:string native schema; native registry returns matches/toolReferences/count, not guaranteed schema installation, execution, authentication or permission. Deferred snapshot removals no longer assert a server disconnect or promise future search outcomes. Native CLI deferred-delta event generation remains disabled; this is tool-use guidance, not a live availability event.",
    "file_delivery": "Native SendUserMessage/Brief declaration under actual message/status:string + attachments:string[] schema -> file handoff, complete Skill deliverable, actual save/install state and audience-facing output. Native attachment metadata and optional file_uuid do not prove a card, phone alert, user read, account installation or publication. No automatic external upload/message, Artifact backend or upstream account-cache semantics are introduced.",
    "simple_mode": "poem-cli/src/runtime.rs:actual POEM_CODE_SIMPLE process flag shared with native discovery; Core refresh rebinds only the exact known mode block, preserving state without importing upstream minimal-mode hook/auth side effects",
    "output_style_personality": "Native outputStyle=friendly/pragmatic selects one actual style fact in output_style_guidance; GPT consumes Codex personality prose while other families retain their source precedence/native style contract. Core exact-default refresh updates the selected style block without changing model identity or custom content.",
    "output_style_pairing": "Native outputStyle=learning only -> missing-purpose Codex pairing interaction for GPT, alongside existing learning/insight components. No live terminal/user presence, forced planning tool, delegated worker or repetitive approval is assumed.",
    "output_style_communication": "Native outputStyle=responsive/final-only only -> actual channel-aware acknowledgement or final-complete preference; Core exact-default refresh rebinds it. Three upstream focus variants share one native final-only rule. No focus-mode UI filtering, hidden tool activity, live terminal, user presence or asynchronous delivery backend is created.",
    "language": "poem-cli/src/runtime.rs:actual configured language binding; PromptProtocol.prepare_prompt",
    "insights_transcript_summary": "poem-cli/src/insights.rs:HttpInsightsModelClient::query transcript fallback",
    "insights_at_a_glance_summary": "PromptProtocol.prepare_prompt:explicit preparation; native at-a-glance remains deterministic",
    "session": "poem-cli/src/runtime.rs:build_default_system_prompt_with_mcp_providers",
    "plan": "poem-cli/src/runtime.rs:active permission_mode=plan",
    "execute": "poem-cli/src/runtime.rs:active non-plan mode",
    "compact": "poem-core/src/compact_summarize.rs:compact_prompt_for_model",
    "compact_partial": "poem-core/src/compact_summarize.rs:compact_prompt_for_model (old prefix only)",
    "compact_restore": "poem-core/src/compact_summarize.rs:apply_model_compact_messages_for_model",
    "agent_summary": "poem-agent/src/summary.rs:SummaryGenerator",
    "title": "poem-cli/src/rename.rs:generate_session_name_with_provider",
    "agent_explore": "poem-cli/src/runtime.rs:builtin_agent_definitions_for_runtime",
    "agent_general": "poem-cli/src/runtime.rs:builtin_agent_definitions_for_runtime; poem-agent/src/worker.rs",
    "agent_generate": "poem-cli/src/tui_app.rs:actual-model agent creation request -> agent_authoring::generation_system_prompt_for_model; absent primary/Claude retains native contract",
    "init": "poem-cli/src/init.rs:render_init",
    "memory_read": "poem-cli/src/runtime.rs:effective memory section",
    "memory_write": "Legacy catalog slot; eligible sources bind real memory_extract/memory_consolidate consumers through consumer_variants; no direct write or persistence claim",
    "review": "poem-cli/src/review.rs:render_review",
    "security_review": "poem-cli/src/security_review.rs:RuntimeSecurityReviewProvider::review",
    "budget": "poem-core/src/real_loop.rs:TokenBudgetDecision::Continue (actual output budget)",
    "persistent": "poem-core/src/real_loop.rs:actual active GoalStore after begin_turn succeeds, rebound to the actual request model on every call",
    "goal_execution": "Same active-goal boundary: missing-slot Claude authorized execution guidance; no assumed unattended user, unlimited budget or new permissions",
    "goal_progress": "Same active-goal boundary: missing-slot Claude conversation updates and unchanged-state suppression; no PushNotification backend or external-send authorization",
    "goal_continuation": "Core observed active GoalStore continuation after actual model end_turn -> per-request model binding; native JSON objective/capabilities/counters and GoalUpdate schema, no invented deadline or blocked-streak protocol",
    "tool_error": "Actual Core/Worker failed tool results -> one scoped notice, including validation/undeclared/reused outcomes. Dangerous-removal guidance applies only when actual host evidence establishes that refusal; generic failure/missing results do not prove nonexecution or rollback. No new guard, sandbox denial, human approval or authorization is inferred.",
}
for name in ("friction_analysis", "interaction_style", "memorable_moment", "on_the_horizon", "session_facets_extraction", "suggestions", "what_works"):
    SCENARIOS["insights_" + name] = "poem-cli/src/insights.rs:HttpInsightsModelClient::query (matching subquery)"


def write(name, text):
    path = DEST / name
    expected = (text.rstrip() + "\n").encode("utf-8")
    if path.is_file() and path.read_bytes() == expected:
        return
    path.write_bytes(expected)


def cell(value):
    return str(value).replace("|", "\\|").replace("\n", " ")


def main():
    DEST.mkdir(parents=True, exist_ok=True)
    fragments = json.loads((CATALOG / "catalog.json").read_text(encoding="utf-8"))["fragments"]
    derivations = {}
    for source in fragments:
        if '#' in source['id']:
            derivations.setdefault(source['id'].split('#', 1)[0], []).append(source['id'])
    entries = []
    for fragment in fragments:
        assert hashlib.sha256(fragment["raw"].encode()).hexdigest() == fragment["sha256"], fragment["id"]
        if fragment["status"] == "baseline":
            consumers = ["active.json: builtin_prompts::for_model / auxiliary, then role-specific call sites"]
        elif fragment["status"] == "conditional":
            if fragment["kind"] in ("tool", "parameter"):
                consumers = ["ToolRegistry::to_tool_definitions_for_model / Worker / adapt_tools -> adapt_tool"]
            else:
                consumers = [SCENARIOS.get(fragment["target"], "NO VERIFIED AUTO CONSUMER")]
        else:
            consumers = ["PromptReference (explicit relevant read only; literal example inputs supplied by caller, no execution or service verification)" if fragment.get('reference_example_inputs') else "PromptReference (explicit relevant read only)"]
        entry = {key: value for key, value in fragment.items() if key not in ("raw", "text")}
        for alias in fragment.get("consumer_variants", {}):
            consumers.append(("adapt_tool native alias: " + alias) if fragment['kind'] in ('tool','parameter') else SCENARIOS.get(alias, "NO VERIFIED AUTO CONSUMER"))
        entry["consumers"] = consumers
        if fragment['target'].startswith('configuration:'):
            consumers.append('poem-cli/src/prompt_protocol.rs:config_schema exact published key -> matching contextual help, source ID/hash and companion references. Schema query only; no active values, grant, enforcement or write claim.')
        if fragment['target'].startswith('permission_reference:'):
            consumers.append('poem-cli/src/prompt_protocol.rs:permission_verdict explicit topic -> contextual reference ID/hash/text; conversion and evidence guidance only, never verified consent, native allow or installed monitoring.')
        if fragment.get('scoped_tool_spec', {}).get('tool') == 'write_stdin' and fragment['target'] == 'PromptProtocol':
            entry['reason'] = 'Partial semantic conversion only: empty-input output observation becomes a native TaskOutput advisory plan using an explicitly supplied native_task_id. Numeric upstream session_id is provenance only; mapping/liveness are not verified. Nonempty stdin, max_output_tokens and unknown fields fail; no PTY or input-writing backend is implemented.'
            consumers.append('poem-cli/src/prompt_protocol.rs:protocol=write_stdin -> actual available TaskOutput call plan; executed=false, dispatch_allowed=false, no dispatch or permission grant')
        if fragment['target'] == 'source-container' and fragment['id'] in derivations:
            entry['derived_resource_ids'] = derivations[fragment['id']]
            consumers.append(f"PromptReference index_only=true -> {len(entry['derived_resource_ids'])} direct registered derivative IDs/status/gates; no completeness or activation claim")
        entry["consumption_mode"] = ("native_configuration_reference" if fragment['target'].startswith('configuration:') else "native_memory_template" if fragment["kind"] == "display_template" and fragment["target"] == "file_memory_content" else "native_attachment_template" if fragment["kind"] == "display_template" and fragment["target"].startswith("attachment_") else "deterministic_display" if fragment["kind"] == "display_template" else "native_host_delivery" if fragment["target"] in ("timer_wakeup", "scheduled_invocation_provenance") else "explicit_preparation" if fragment["target"] in ("browser_workflow", "artifact_workflow", "shell_environment", "insights_at_a_glance_summary") else "adapted_reference" if fragment["status"] == "reference" and (fragment.get('reference_bindings') or fragment.get('reference_example_inputs')) else "reference_read" if fragment["status"] == "reference" else "conditional_runtime")
        if fragment['target'].startswith('permission_reference:'):
            entry['consumption_mode'] = 'native_permission_reference'
        if entry.get('derived_resource_ids') or (fragment.get('scoped_tool_spec', {}).get('scope_kind') == 'forwarder_or_dynamic' and fragment.get('reference_bindings')):
            entry['consumption_mode'] = 'source_index'
            if not entry.get('derived_resource_ids'):
                consumers.append('PromptReference index_only=true -> verified factory reference_bindings and bound target status/gates; source code remains non-executable reference data')
        if fragment.get('reference_bindings', {}).get('canonical_consumer'):
            entry['consumption_mode'] = 'native_equivalent'
            consumers.append('Explicit semantic equivalent -> canonical_consumer selected first; same native text/gates are deduplicated. Not an inferred Rust include/call relation or an additional runtime capability.')
        entry["activation"] = "Not a per-request execution claim; family, model, variant, state, capabilities and budgets must match."
        entries.append(entry)
    assert not any("NO VERIFIED AUTO CONSUMER" in entry["consumers"] for entry in entries)
    # explicit_preparation is not automatic session injection.
    counts = Counter(fragment["status"] for fragment in fragments)
    families = {family: dict(Counter(fragment["status"] for fragment in fragments if fragment["family"] == family)) for family in ("gpt", "claude", "generic")}
    write("completion.json", json.dumps({"scope": "local supplied snapshots; source inventory and implemented consumers, not live-model efficacy", "total": len(entries), "counts": dict(counts), "families": families, "consumption_modes": dict(Counter(entry["consumption_mode"] for entry in entries)), "entries": entries}, ensure_ascii=False, indent=2))
    lines = ["# 全量来源处置清单", "", "baseline：经 active.json 接入；conditional：具备条件消费入口，仍受模型、场景、变体和预算限制；reference：仅可显式检索，不自动启用。", "", "每条原文、适配文本和哈希见 catalog.json；这里逐条给出消费者、变量及处置理由。原始文件、JSON 字段、源码容器和抽出的描述分别计数，不能把总数当作独立生效提示词数。", "", "| 来源 ID | 状态 | 类型 / 目标 | 消费入口 | 运行时变量 / 条件 | 理由 |", "| --- | --- | --- | --- | --- | --- |"]
    prepared_count = sum(entry["consumption_mode"] == "explicit_preparation" for entry in entries)
    lines[2] += f" Explicit preparation is distinct from automatic injection ({prepared_count} resources). completion.json includes consumption_mode, gates, original_variables and excluded_segments."
    lines[2] += " native_host_delivery 表示已接通桌面与存活 stdio app-server 的原生 meta 输入，包括 GUI 已初始化非当前会话内存任务；不代表队友、离线会话、HTTP 记忆调度协议或跨进程确认投递已经完成，持久任务仍按工作区 owner 消费。"
    lines[2] += " adapted_reference 表示已适配的按需工作流或示例模板：reference_bindings 给出可读取的真实伴随资源 ID，reference_example_inputs 列出调用者必须提供的示例输入；不等于已绑定真实值、已安装或自动执行。"
    lines[2] += " native_configuration_reference 表示显式查询已发布原生配置键时，PromptProtocol.config_schema 一并返回的适配帮助及来源 ID/哈希；不返回当前配置值，不证明后端强制执行，也不写设置或授予权限。无对应原生键的说明仍按需检索。"
    lines[2] += " native_permission_reference 表示 permission_verdict 显式选择 topic 时返回的授权范围/来源说明；不确认发件人、用户同意或通道真实性，不安装上游分类器或执行拦截。block XML 仅转换为非授权性的参考 verdict，block=no/allow/low 均不会成为原生 allow。"
    lines[2] += " PromptReference 的排除片段只返回原因和字符数，完整原文通过 raw=true 与 next_offset 分页读取，避免元数据重复携带整份原文。"
    lines[2] += " native_equivalent 表示已明确映射到 canonical_consumer 的语义等价来源，共用原生正文和条件；运行时先选规范来源并去重，不是新增工具能力，也不证明源码 include/call 关系。"
    lines[2] += " source_index 表示源码容器已有直接派生记录，或动态包装已有经静态根导入/调用核对的工厂链接；可用 PromptReference 的 id + index_only=true 查看精简索引及 bound_resources 的目标状态/条件。completion.json 的 derived_resource_ids 和 reference_bindings 列出准确 ID。容器、包装和派生记录分别计数，不等于完整提取、执行分支或所有目标已接通。"
    for entry in entries:
        requirements = entry["variables"] + entry.get("gates", []) + ["literal example input: " + name for name in entry.get("reference_example_inputs", {})]
        lines.append("| " + " | ".join(cell(value) for value in (entry["id"], entry["status"], entry["kind"] + "/" + entry["target"], "; ".join(entry["consumers"]), ", ".join(requirements), entry["reason"])) + " |")
    write("completion.md", "\n".join(lines))

    write('native-plan-adaptation.json', json.dumps({
        'scope':'Native plan tool observation and consumer adaptation; not human-decision provenance or whole-plan approval',
        'sources':[e['id'] for e in entries if e['target'] in ('plan_exit_result','plan_reference') or e['id'].rsplit('/',1)[-1] in ('tool-description-enterplanmode-ambiguous-tasks.md','tool-description-exitplanmode.md','tool-description-exitplanmode-diskless-session.md','plan-exit.txt')],
        'consumers':['ExitPlanMode native I/O','ToolRegistry host session path normalization and dispatch authorization stamp','RealCoreBackend native_plan_observed -> actual ModelRequest plus QueryEvent history'],
        'file_states':['saved','read','missing','not_requested'],
        'limits':{'native_excerpt_utf8_bytes':2048,'path_utf8_bytes':512,'path_json_bytes':1024,'observation_json_bytes':3200,'event_utf8_bytes':6000,'guide_bytes_per_consumer':1200},
        'permission_semantics':'PermissionGranted authorizes this dispatch only. PermissionResponse has no human-decision origin; mode state, user edit, whole-plan approval, team creation and message delivery are not inferred.',
        'path_semantics':'Production registry uses the host-selected session plan path; unbound explicit paths and mismatched paths fail before I/O, including permission-granted dispatch. Standalone native Tool callers remain trusted; no new symlink containment guarantee is claimed.',
        'io_semantics':'Read/write/directory errors propagate. Existing host plan text remains the normalized plan snapshot and may be written again; saved means actual successful I/O, not human authorship. Post-I/O verification errors do not roll back prior persistence.',
        'negative_evidence':'Raw JSON fields, legacy planWasEdited/isAgent/hasTaskTool flags, tool name alone and error results do not trigger the native observation or create authorization.'
    },ensure_ascii=False,indent=2))

    write('output-limit-recovery-adaptation.json', json.dumps({
        'source':'claude/system-prompts/system-reminder-output-token-limit-continuation.md',
        'consumer':'poem-core real_loop::handle_max_output_tokens_recovery after RecoveryAction::Continue',
        'gate':'event:native_output_limit_recovery',
        'native_origins':['provider_stop','provider_error'],
        'observation_fields':['origin','retained_partial_public_text','recovery_attempt','request_max_output_tokens'],
        'retained_text_rule':'Current successful response only: non-meta Assistant message with nonempty public text. Older history, private thinking, metadata and streaming deltas without retained messages do not establish retained public text. Provider errors conservatively record false.',
        'model_policy':'Actual ModelRequest.model; native consumer slot uses primary family first and Claude only for missing source. No model replacement.',
        'retry_policy':'Existing max-output recovery limit and escalation decisions remain authoritative. Initial cap escalation returns before continuation guidance; exhausted recovery adds no new guidance. This is not a new retry loop.',
        'history':'Native guide and structured observation are User/is_meta in the actual retry request and QueryEvent::Message history; they are not human instructions or authorization.',
        'budget':'Complete-fragment guidance budget 2000 UTF-8 bytes, followed by fixed-field native observation only; no source response text or arbitrary error body is copied.',
        'presentation':'No assertion of separate UI blocks or hidden truncated content. Incomplete line/list/table/fence recovery applies only when a partial public response is retained.',
        'related_sources':[
            {'id':'claude/system-prompts/system-prompt-analysis-instructions-for-full-compact-prompt-recent-messages.md','consumer':'actual scoped recent-segment summarization; scope:recent_tail; no old-prefix injection'},
            {'id':'claude/system-prompts/system-prompt-phase-four-of-plan-mode.md','consumer':'native plan-state prompt assembly under normal primary-family selection; conditional final-plan content, no numbered phase assertion'}
        ]
    },ensure_ascii=False,indent=2))

    write('tool-truncation-adaptation.json', json.dumps({
        'sources':['claude/system-prompts/system-reminder-file-truncated.md','claude/system-prompts/system-reminder-mcp-output-truncation-warning.md','claude/system-prompts/system-reminder-read-truncation-retry-guidance.md'],
        'consumers':['Core existing successful ToolResult prefix truncation branch','Core existing append_host_read_notice JSON boundary','Core MCP structured-output model projection shared with ToolExecutor'],
        'events':['tool_output_truncated','read_partial_view'],
        'output_units':'Core existing 50000 UTF-8 byte prefix; adjusted to a character boundary. Marker now says bytes, not chars. No new size limit or truncation policy.',
        'truncation_fields':['tool','tool_use_id','original_bytes','retained_prefix_bytes'],
        'mcp_projection_fields':['projection=mcp_content_blocks','omitted_images','omitted_content_blocks','text_truncated','unsupported_content_blocks','text_budget_chars'],
        'mcp_projection':'Share the existing bounded converter with ToolExecutor. Core projects successful MCP structured output after post-hook rewriting, preserving images/resources/structuredContent while excluding client-only metadata. Its Unicode character budget is distinct from the legacy UTF-8 byte-prefix fallback. Native typed counts select the reminder; no parsing of server-authored warning strings.',
        'read_window_fields':['startLine','totalLines','numLines'],
        'read_semantics':'Only actual nonempty text Read with numLines < totalLines reports a partial view. Empty-file and offset-beyond-file notices retain existing semantics. A requested slice does not prove accidental output loss.',
        'model_policy':'Actual ModelRequest.model and per-consumer primary-family selection; Claude fills missing Read/MCP reminder consumers without changing the model.',
        'history':'Tool notices and native post-hook outcomes/contexts emit QueryEvent::Message after ToolFinished; LSP/background/plan use their separate delivery paths. Core groups tool-result batches before request processing, preserving meta messages after results and not crossing ordinary user text.',
        'implementation_scope':'Extend existing result branches and return typed MCP projection counts from the existing converter. No repeated input-validation layer, permission guard or retry loop.',
        'limits':'Truncated JSON is an incomplete tool-result text prefix, not a complete Read schema or file-line count. No full output file, token limit, pagination API, successful follow-up read or complete-file coverage is inferred. MCP projection counters cover the native image, block and text limits and unsupported types; they do not prove full retained-output retrieval or provider-side image support. Generic persisted-output consumers and worker-specific source delivery still require audit.'
    },ensure_ascii=False,indent=2))

    write('native-web-reading-adaptation.json', json.dumps({
        'sources':['agent-prompt-web-reading-specialist.md','agent-prompt-web-fetch-agent-usage-guidance.md','system-reminder-web-fetch-untrusted-content-reporting-guidance.md'],
        'newly_integrated_sources':2,
        'specialist':{'type':'web-fetch','tools':['WebFetch'],'model':'inherit actual parent/child selection','max_turns':15,'usage':'Native AgentDefinition.when_to_use is consumed by the existing agent listing/description path','refresh':'Same exact native specialist-prefix and dynamic-facts boundary used by guide/statusline; custom definitions and explicit fork overrides stay authoritative'},
        'native_fetch_contract':'Required url and prompt fields. Native WebFetch can return markdown, processed text or redirect/error data, not guaranteed upstream raw tagged content or saved binary artifacts.',
        'text_consumers':['web_fetch_apply::apply_prompt_to_markdown','web_fetch_process::default_process_prompt'],
        'protocol_conversion':'Replace the Anthropic-only raw-content call for these plain text subqueries with ModelProvider::stream_message and stream=false. Actual configured provider routes Chat Completions, Responses or Anthropic Messages. Existing server-side WebSearch raw-tool protocol is unchanged.',
        'model_policy':'for_model(provider.model()).role uses Codex/Claude/opencode primary policy. Missing web-specific slots use Claude. No provider/model switch or upstream model alias is invented.',
        'untrusted_content':'Existing session source also binds the actual web_extract consumer; remove the false assumption that an upstream wrapper tag or fresh fetch exists. Report relevant embedded instructions as source content without executing them or granting authority.',
        'text_result':'Keep assistant text once, use deltas only if complete text is absent, preserve native errors and reject empty, output-limited or tool-requesting stops; no tool execution loop or extraction-success fabrication',
        'utf8':'Keep existing 100000/120000 byte content caps, retain a valid UTF-8 prefix, and label process truncation in bytes rather than characters.',
        'verification_scope':'Existing specialist main/child tests now cover three roles and three model families; new text-consumer HTTP tests cover both consumers, three protocols and GPT/Claude/generic models. These use local model fixtures, not live website/provider queries.',
        'limits':'No promised browser login, binary-file harness note, persisted agent endpoint, site-wide permanent failure, quota state or permission bypass. Child role tools are filtered by native capabilities; explicit main-thread role selection adds no new mechanical tool filter. Authenticated retrieval, binary lifecycle and real remote network behavior remain separate consumers.'
    },ensure_ascii=False,indent=2))

    write('native-fork-adaptation.json', json.dumps({
        'sources':['agent-prompt-worker-fork.md','agent-prompt-inherited-context-for-worktree-sub-agent.md','system-prompt-forked-conversation-worktree-isolation-guidance.md','system-prompt-subagent-carried-user-consent-history.md'],
        'parent_authoring_sources':['system-prompt-fork-usage-guidelines.md','system-prompt-forked-agent-guidance.md','system-prompt-fresh-subagent-delegation-example.md','system-prompt-non-fork-subagent-delegation-examples.md','system-prompt-subagent-delegation-examples.md'],
        'gate':'state:native_fork',
        'consumers':{
            'CLI':'context_for_agent_launch resets native child agent_is_fork from AgentLaunchRequest.is_fork; existing OperationProvider binds current request guidance for normal and callback provider calls',
            'foreground':'RealForegroundAgentRuntime binds each actual request immediately before provider dispatch',
            'background':'TaskAgentRuntime BoxedProvider carries the native is_fork fact and binds each AgentWorker ModelRequest'
        },
        'model_policy':'Actual ModelRequest.model; Codex for GPT, Claude for Claude, opencode for other models and Claude fills missing fork slots. Guidance does not change the request model.',
        'protocol':'Native prompt/history messages carry the directive and any inherited transcript. Replace upstream tag/JS variables, fixed maxTurns=200, one-shot lifecycle claims and worktree assertions with actual native task/result/permission constraints.',
        'preserved':['explicit parent/custom system content','native model and tool declarations','existing permission and capability policies','normal subagent requests when is_fork=false','retained Core/Worker history without accumulating source guidance'],
        'workspace':'Native CLI Agent isolation=worktree launch remains explicitly unsupported; separate EnterWorktree/ExitWorktree tools are distinct consumers. A fork label or cwd is not allocation proof. Re-read current files; translate inherited paths only with actual known roots and repository relationship.',
        'verification_scope':'Three model families, positive and negative launch state, CLI Chat Completions-compatible SSE requests, native foreground provider capture and actual background Worker completion channel and TaskManager terminal state. This is not fork-specific native Anthropic Messages/Responses wire verification.',
        'fallback_model_binding':'TaskAgentRuntime accepts a host-resolved primary model. inherits_model requires that binding; other launches use explicit request.model or the bound primary model. No guessed default. Missing/empty model fails before provider creation or task registration. The host still resolves provider aliases and actual effective child model.',
        'fallback_history':'AgentSubagentContextPlan prepares initial messages once, filtering incomplete parent tool calls and preserving the actual fork prompt messages or directive fallback. AgentWorkerConfig.initial_messages carries that prepared history; empty retains existing initial_prompt behavior. Native definition system text and turn limits are preserved.',
        'native_tool_scope':'Foreground and TaskAgentRuntime accept actual host ToolDefinition records; both intersect explicit allow/deny and exact fork-name scope. No schema is synthesized from a tool name. Worker adapts those descriptions for the selected model and rejects undeclared names before executing. The foreground/background three-family matrix executes a real allowed tool and observes its result in the next request; standalone Worker checks cover undeclared calls.',
        'native_handoff':'Fork child boilerplate preserves the requested output contract, actual permissions and missing-decision reporting; no implicit commit or blanket silence. Historical parent calls retain protocol pairing with unavailable-result error placeholders, not fake successful reads. Native recursive-fork protection uses the host query_source; quoted boilerplate text is not launch-state evidence.',
        'limits':'No new worktree allocator, cleanup protocol, script orchestrator, StructuredOutput return consumer, approval grant, recursive-delegation tool filter or forced completion is implemented. The host must supply the actual tool definitions and resolve model aliases. Read-file state cloning, thinking state and API-format-specific fork wire coverage remain separate runtime audits.'
    },ensure_ascii=False,indent=2))

    write('native-compact-text-contract.json', json.dumps({
        'source':'claude/system-prompts/agent-prompt-summarization-no-tools-guard.md',
        'consumer':'poem-core compact_summarize::request_compact_summary_scoped, after selecting normal or recent-segment instructions and resolving provider.model()',
        'gate':'operation:compact_summarize',
        'scope':['old-prefix summary subquery','explicit recent-segment summary subquery'],
        'model_policy':'Actual provider.model(), with normal primary-family policy and Claude fallback for the missing compact_no_tools slot; no model/provider replacement',
        'output_sections':['Objective','Work State','Relevant Files','Key Commands and Errors','Next Move','Important Details'],
        'native_protocol':'ModelRequest tools is empty, streaming is false, and this summarization path does not run a tool executor. Existing empty/error/output-limit/tool-requesting stop rejection remains unchanged.',
        'source_conversion':'Replace SUMMARY_REPLY_SHAPE_DESCRIPTION and upstream analysis/summary wrapper variants with the existing public structured-text summary. No private reasoning output, one-turn rhetoric, fabricated tool execution or upstream JS.',
        'wire_coverage':'Local HTTP tests inspect Chat Completions, Responses and Anthropic Messages across GPT/Claude/generic selections, for both summary scopes. The existing HTTP regression is included in prompt-filtered validation.',
        'limits':'This source applies to actual model summary subqueries, not every local truncate/collapse operation or unrelated title/JSON agent. Source injection does not itself prove complete semantic summary coverage. Historical tool text is not a fresh operation or new user authorization.'
    },ensure_ascii=False,indent=2))

    write('native-specialist-adaptation.json', json.dumps({
        'sources':['agent-prompt-claude-code-guide.md','agent-prompt-claude-guide-agent.md','agent-prompt-status-line-setup.md','data-claude-code-live-documentation-sources.md','data-claude-code-agent-proxy-troubleshooting-guide.md'],
        'consumers':['runtime::builtin_specialist_prompt and native built-in role definitions','runtime selected built-in main-role branch','agent_runtime::context_for_agent_launch after actual child model/workspace resolution','Core model_refresh::refresh_builtin_prompt before actual provider requests'],
        'selection':'GPT Codex role, Claude Claude role, other models opencode role; missing specialist slots fall back to Claude. Only matching role sources are selected.',
        'roles':['general-purpose','Explore','Planner','poem-code-guide','statusline-setup','web-fetch'],
        'refresh':'Exact known built-in prefix match at the shared dynamic boundary. Rebind model prefix while preserving runtime suffix bytes. Do not infer a built-in role from arbitrary custom text.',
        'facts':['actual cwd','actual native settings path facts','package version and OS','configured default shell and environment name','effective provider name/format and custom-base-url presence','statusLine presence','configured disableAllHooks/assistant mode','native statusline stdin field/type shape'],
        'statusline_stdin_fields':['session_id','cwd','permission_mode','model.id','model.display_name','workspace.current_dir','workspace.project_dir','workspace.added_dirs','version','message_count'],
        'tools':{'guide':['Glob','Grep','Read','WebFetch','WebSearch','PromptProtocol','PromptReference'],'statusline':['Read','Edit','PromptProtocol'],'authority':'Existing child capability intersection and native permissions. Main role selection does not introduce new mechanical filtering of main-thread tools.'},
        'preserved':['explicit fork prompt override','custom agent definitions','global custom system override','native helper trust/managed-hook policy','actual helper timeout and output limit'],
        'data_boundary':'Quoted JSON facts contain no API key, header values, proxy URL, invented current counters or upstream JS execution. Resolved target paths do not prove existence or permission.',
        'limits':'No new native SDK, hosted service, relay endpoint or documentation URL is invented. Read/Edit availability does not prove creation of missing scripts/config, shell execution, settings reload or rendered statusline success. Guide remains excluded from the existing SDK entrypoint. PromptProtocol is advisory and PromptReference does not install or execute sources.'
    },ensure_ascii=False,indent=2))

    write('native-git-workflow-adaptation.json', json.dumps({
        'sources':['agent-prompt-quick-git-commit.md','agent-prompt-quick-pr-creation.md','agent-prompt-pull-request-creation.md','system-prompt-git-status.md','system-prompt-shared-git-stash-safety.md'],
        'consumers':{
            'poem commit':'prepare_git_prompt publish=false -> run_restricted_prompt_operation Git{publish:false}',
            'poem commit-push-pr':'prepare_git_prompt publish=true with explicit not_requested PR lookup -> restricted Git{publish:true}',
            'request_binding':'Existing OperationProvider binds fresh guidance to actual ModelRequest.model for normal/streaming/retry/tool turns without modifying retained core history or custom system content'
        },
        'preparation':{
            'scope':'git_command_preparation_snapshot',
            'commands':['git status','git diff --cached','git diff','git branch --show-current','git log --oneline -10'],
            'fields':['status','staged_diff','unstaged_diff','branch','recent_commits.state/output/diagnostic','comparison.state/reference/commits/diff/source/diagnostic','pr_lookup.state/scope'],
            'first_commit':'Separate staged/unstaged diffs do not assume HEAD. History or comparison-base resolution failure is explicitly unavailable, never empty or successful. Comparison log/diff read errors stop preparation with the native error.',
            'comparison':'Cached origin/HEAD, otherwise verified existing local main/master; labeled comparison ref rather than current remote default. Log and full diff cover the selected base..HEAD scope when available.',
            'data_boundary':'JSON-quoted observations replace native macro string substitution. Repository text containing command/template markers stays literal data; no upstream JS or arbitrary source macros execute.',
            'identity':'No invented SAFEUSER/whoami or upstream attribution values',
            'pr_lookup':'Local preparation records not_requested and no longer executes gh directly. Existing PR discovery and any remote calls must use actual native Bash/gh tools and permissions; a failed or unrequested lookup does not establish absence.'
        },
        'native_scope':{
            'commit':'One relevant new commit; advertised Bash and read tools subject to existing capability intersection and native permissions',
            'publish':'One scoped commit/push/PR create or update; read tools and existing ToolSearch boundary retained, without additional MCP writer grants',
            'removed_temporary_rules':['Bash(gh pr merge:*)','Bash(git checkout --branch:*)'],
            'preserved':'Existing deny/ask/capability constraints, unrelated work, signing/hooks, actual shell and sequential result checks. No auto stash, WIP commit, force push, reset, history rewrite, git configuration change, install, mention or external notification.'
        },
        'protocol_conversion':'Use actual native Bash tool description, including Windows PowerShell compatibility or explicit Bash/WSL configuration. Upstream single-message and inline-only file refusals are not host enforcement. A body/message file requires actual tools and permissions.',
        'code_scope':'Reuse restricted operation/provider binding and native command reader. Replace duplicate fixed prompt/macro expansion functions with one Git preparation function used by both native commands; no new guard/retry/framework.',
        'limits':'No live commit-hook, push, GitHub authentication or PR mutation success is claimed by local prompt/model-wire tests. Standalone upstream PR workflow is adapted as a component of the existing command, not advertised as a new native command.'
    },ensure_ascii=False,indent=2))

    write('native-mcp-state-adaptation.json', json.dumps({
        'sources':['system-reminder-mcp-resource-no-content.md','system-reminder-mcp-servers-failed-to-connect.md','system-reminder-mcp-servers-failed-to-connect-guidance.md','system-reminder-mcp-server-connection-retry-guidance.md'],
        'empty_resource':{
            'producer':'ReadMcpResourceTool existing McpResourceProvider.read_resource typed Vec; contents.is_empty() at native producer',
            'native_type':'NativeEmptyMcpResource {server,uri}; no Deserialize and no arbitrary tool-result JSON activation',
            'consumer':'Core successful result after native post-hook integration; event native_mcp_resource_empty under actual ModelRequest.model',
            'fields':['tool','tool_use_id','contents_count=0','server','uri'],
            'provenance':'A native provider returned zero contents. A nonempty record with empty text or a saved-blob field is not an empty-list event. Error results do not emit this observation. Post-hook replacement does not change the earlier native-provider observation.',
            'history':'Same User/is_meta observation reaches the next request and QueryEvent::Message after ToolFinished; existing tool-batch grouping retained',
            'bounds':'Existing host-event 2000-character evidence excerpt; no reconstruction of cut identifiers or claim of full URI when omitted',
            'limit':'Legacy McpReadResource flattens to provider text and does not supply this typed record; it is not claimed covered'
        },
        'failure_snapshot':{
            'producer':'Current workspace-scoped McpRuntimeController.diagnostics_for_context at CLI default system-prompt assembly',
            'states':['failed','startup_timed_out'],
            'filters':'Currently configured enabled servers allowed by the current native context policy',
            'fields':['scope=controller_snapshot_at_prompt_assembly','failed_count','omitted_records','records.name','records.name_truncated','records.state','records.error_present','records.generation'],
            'budget':'At most 10 records; names at most 256 Unicode characters with an explicit truncation marker. Raw endpoint errors, command arguments, URLs, headers and environment are not copied.',
            'not_failures':['on_demand','disabled','disconnected','policy_blocked','source_blocked','unknown','unattempted'],
            'semantics':'Snapshot only; no fresh probe, timer, background retry, command execution, automatic reconnect or permanent capability claim. Newly assembled requests replace the earlier snapshot after native state/config changes.',
            'model_policy':'Default main prompt source selection uses configured request model and primary-family/Claude fallback; custom system prompts remain authoritative. No new mid-turn MCP state pump is claimed.',
            'limits':'Worker-specific state guidance, plugin-host/connection-scope completeness, authentication-specific reminders and live reconnect lifecycle consumers remain to audit'
        },
        'retry_protocol':'McpListTools may trigger selected native on-demand discovery under actual authorization, source guards and supervisor state. McpCall and resources/read remain distinct operations. ToolSearch does not reconnect. No upstream interval or retry-success assertion.',
        'code_scope':'One native observation type/optional metadata field; classification at the existing provider boundary and ordinary prompt assembly. No new validation stack, backend or retry framework.'
    },ensure_ascii=False,indent=2))

    write('native-hook-adaptation.json', json.dumps({
        'sources':['claude/system-prompts/system-reminder-hook-success.md','claude/system-prompts/system-prompt-hooks-configuration.md'],
        'reused_sources':['system-reminder-hook-blocking-error.md','system-reminder-hook-additional-context.md','system-prompt-hook-feedback-handling.md'],
        'native_type':'poem_hooks::executor::HookExecutionResult; no new wrapper or external JSON outcome parser',
        'phases':{'PostToolUse':'successful ToolExecution with is_error=false','PostToolUseFailure':'ToolExecution is_error=true or ToolError'},
        'fields':['phase','tool','tool_use_id','hook_name','allow','message','message_truncated','prevent_continuation_requested','output_rewrite_provided'],
        'reason_chars':2000,
        'outcome_semantics':'allow=true may accompany a nonblocking native runtime warning. An outcome is not human approval, full command success, undo, a mode change or authorization of later work. Stop requests are reported as requests; no new stop lifecycle is claimed.',
        'result_preservation':'Native ToolResult is carried directly when no rewrite is supplied. An actual output rewrite replaces content and clears stale structured_output; original tool error status remains unchanged.',
        'history':'Native post-hook outcomes and additional contexts are User/is_meta in retry requests and QueryEvent::Message after ToolFinished; no synthetic results for empty/disabled/unmatched hook lists.',
        'batch_protocol':'At the request-processing entry, combine consecutive user tool-result messages across host User/is_meta notices, then retain those notices in order. Ordinary User text, Assistant and System remain boundaries. This covers current and restored rounds without changing tool IDs or metadata bodies.',
        'configuration':'Existing config_guide operation, PromptProtocol config_schema/config_validate and permission-gated ConfigureSettings; declared events/types and valid settings do not prove live dispatch or backend availability.',
        'remaining':'No new command sandbox, MCP callback, Stop-hook enforcement or scheduled lifecycle backend is implemented. Native command-hook diagnostic must be verified separately; model fixtures do not prove OS command execution.'
    },ensure_ascii=False,indent=2))

    # Factory inventory is distinct from both source files and parameter views.
    scoped = [e for e in entries if e.get('scoped_tool_spec') and e['kind'] != 'parameter']
    parameters = [e for e in entries if e.get('scoped_tool_spec') and e['kind'] == 'parameter']
    legacy = [e for e in entries if e['target'] == 'legacy-tool-description']
    inventory = {
        'scope': 'Static production Rust factory extraction; never executes upstream code. Forwarders, compatibility IDs and source containers are not independent active prompts. CurrentTime reads the actual native UTC OS clock. Async user-message/question sources preserve their purpose through native SendUserMessage/AskUserQuestion fields and observed results, without importing an asynchronous queue, acknowledgement/resume or phone-delivery guarantee.',
        'counts': {'scoped_records': len(scoped), 'scope_kinds': dict(Counter(e['scoped_tool_spec'].get('scope_kind', 'helper') for e in scoped)),
                   'conditional_records': sum(e['status'] == 'conditional' for e in scoped), 'parameter_views': len(parameters), 'legacy_reference_ids': len(legacy)},
        'entries': [{k:e.get(k) for k in ('id','status','target','reason','sha256','gates','original_variables','consumer_variants','scoped_tool_spec')} for e in scoped],
        'parameter_views': [{k:e.get(k) for k in ('id','target','parameter_fields','gates')} for e in parameters],
        'legacy_reference_ids': [e['id'] for e in legacy],
    }
    write('codex-tool-spec-extraction.json', json.dumps(inventory, ensure_ascii=False, indent=2))
    extraction_lines = ['# Codex 工具工厂提取与适配', '',
        '按生产函数边界识别工具；排除测试模块和测试函数，不执行 Rust/JavaScript。转发函数、源码容器、历史兼容 ID 和参数视图分别计数，不能作为独立生效提示词相加。', '',
        '统计：' + json.dumps(inventory['counts'], ensure_ascii=False), '',
        '逐字段选择本族来源；缺少该字段时补用 Claude。已有来源的门控或预算不满足时不绕过。此表为静态证据，实际工具、类型、权限和结果仍由宿主决定。', '',
        '| 来源 | 工具 / 工厂 | 类型 | 状态 / 宿主目标 | 理由 |', '| --- | --- | --- | --- | --- |']
    extraction_lines += ['| ' + ' | '.join(cell(v) for v in (e['id'], (e['scoped_tool_spec'].get('tool') or '') + ' / ' + e['scoped_tool_spec']['factory'], e['scoped_tool_spec'].get('scope_kind','helper'), e['status'] + ' / ' + e['target'], e['reason'])) + ' |' for e in scoped]
    write('codex-tool-spec-extraction.md', '\n'.join(extraction_lines))
    native_adapters = [{k:e.get(k) for k in ('id','status','target','variant','gates','original_variables','reason','sha256')}
        for e in entries if e['family']=='claude' and e['id'].rsplit('/',1)[-1].removesuffix('.md') in NATIVE_TOOL_RULES]
    write('native-core-tool-adapters.json', json.dumps({
        'scope':'Explicit native core-tool adapters. Budget variants are alternatives; actual native fields/types gate them. Not a per-request activation claim.',
        'counts': {'sources':len(native_adapters), 'variants':dict(Counter(e['variant'] for e in native_adapters))},
        'entries':native_adapters},ensure_ascii=False,indent=2))
    opencode_adapters=[{k:e.get(k) for k in ('id','status','target','variant','gates','original_variables','consumer_variants','reason','sha256')}
        for e in entries if e['id'].startswith(OPENCODE_TOOL_PREFIX) and e['id'][len(OPENCODE_TOOL_PREFIX):] in OPENCODE_TOOL_RULES]
    write('opencode-native-tool-adapters.json',json.dumps({
        'scope':'All supplied opencode tool text templates, adapted to actual native contracts. Source containers remain data; aliases and per-field fallback do not alter the requested model.',
        'count':len(opencode_adapters),'entries':opencode_adapters},ensure_ascii=False,indent=2))
    compact_references=[{k:e.get(k) for k in ('id','status','target','gates','original_variables','reason','sha256')}
        for e in entries if e['target']=='compact_reference_restore']
    write('compact-reference-adaptation.json',json.dumps({
        'scope':'Model-aware and local compaction preserve historical data. Guidance is rebound for the actual core ModelRequest, including pre-flight and retry reductions. Presence is not proof of a new live operation, invocation or authorization.',
        'envelope':{'kind':'poem.compact.references','version':1,'message_role':'user','is_meta':True,'text_blocks':{'data_only':1,'model_bound':2},
                    'scopes':['old_prefix','recent_segment','local_transform'],'file_origins':['successful_read_request','carried_reference_hint']},
        'limits':{'tracked_call_ids':256,'items_per_kind':16,'file_items_serialized_bytes':1600,'skill_items_serialized_bytes':800,'guidance_bytes':1800,'message_text_bytes':6000,'pending_guidance_context_token_estimate':450},
        'local_reduction_policy':'Preserve original history when retained hints plus reserved guidance would eliminate the estimated token reduction. No-op transformations emit no new reference envelope.',
        'consumers':['poem-core/src/compact_summarize.rs:apply_model_compact_messages_for_model',
                     'poem-core/src/compact.rs:automatic model-summary application',
                     'poem-cli/src/compact.rs:apply_model_backed_compact_messages -> apply_recent_compact_summary_for_model',
                     'poem-core/src/context_authority.rs:transform -> compact_references::preserve_local',
                     'poem-core/src/compact.rs:compact/compact_with_strategy/context_collapse/reactive_compact',
                     'poem-core/src/staged_compaction.rs:compact including sliding window',
                     'poem-core/src/real_loop.rs:actual request refresh before pre-flight and provider, including retry iterations'],
        'entries':compact_references},ensure_ascii=False,indent=2))

    # Static source resolution for every registered consumer slot and bundled
    # model. This does not assert that its gates passed in a live request.
    bundles = json.loads((CATALOG / "active.json").read_text(encoding="utf-8"))["models"]
    slots = sorted({(f["kind"], target, field) for f in fragments if f["status"] in ("baseline", "conditional") and f["kind"] in ("scenario", "tool", "parameter") for target in [f["target"], *f.get("consumer_variants", {})] for field in (f.get('parameter_fields') or ['command','run_in_background','prompt'] if f['kind']=='parameter' else [''])})
    resolutions = []
    for model_key in sorted(bundles):
        primary = model_key.split("/", 1)[0]
        for kind, target, field in slots:
            def candidates(family):
                return [f for f in fragments if f["family"] == family and f["kind"] == kind and (f["target"] == target or target in f.get("consumer_variants", {})) and (not field or field in (f.get('parameter_fields') or ['command','run_in_background','prompt'])) and f["status"] in ("baseline", "conditional") and (f.get("model") is None or model_key == "gpt/" + f["model"])]
            source = primary if candidates(primary) or primary == "claude" else "claude"
            available = candidates(source)
            resolutions.append({"model_bundle": model_key, "kind": kind, "consumer": target, "primary_family": primary,
                "parameter_field":field or None,
                "source_family": source if available else None, "claude_fallback": source != primary and bool(available),
                "sources": [f["id"] for f in available], "variants": {f["id"]:f.get("consumer_variants", {}).get(target, f["variant"]) for f in available}, "gates": sorted({gate for f in available for gate in f.get("gates", [])}),
                "activation": "Static policy only. Baseline uses its bundle; conditional requires actual variant, host values, state, capability and budget. Existing primary conditions cannot be bypassed through fallback."})
    write("consumer-resolution.json", json.dumps({"policy": "Codex for GPT; Claude for Claude; opencode for other models; Claude fills missing consumer slots without changing the requested model.", "entries": resolutions}, ensure_ascii=False, indent=2))
    resolution_lines = ["# 模型与消费者来源解析", "", "此表逐槽位说明来源优先级和 Claude 补缺；不是实际触发证明。已有本族来源的门控、变量或预算不满足时，不通过换来源绕过。", "", "| 模型 bundle | 类型 | 消费槽位 | 优先来源 | 实际候选来源 | Claude 补缺 | 来源数 |", "| --- | --- | --- | --- | --- | --- | ---: |"]
    resolution_lines += ["| " + " | ".join(cell(x) for x in (r["model_bundle"], r["kind"], r["consumer"]+('.'+r['parameter_field'] if r['parameter_field'] else ''), r["primary_family"], r["source_family"] or "none", r["claude_fallback"], len(r["sources"]))) + " |" for r in resolutions]
    write("consumer-resolution.md", "\n".join(resolution_lines))

    tool_source = ROOT / "crates/poem-tools/src/additional_tools.rs"
    names = re.findall(r'ToolInfo\s*\{\s*name:\s*"([^"]+)"', tool_source.read_text(encoding="utf-8"))
    # These native tools are registered outside the shared ToolInfo metadata.
    for extra in ("PromptReference", "PromptProtocol", "ConfigureSettings"):
        if extra not in names:
            names.append(extra)
    tool_lines = ["# 工具提示词覆盖", "", "此表覆盖宿主 ToolInfo 元数据中的全部名称，并补列独立注册的 PromptReference、PromptProtocol 和 ConfigureSettings。ConfigureSettings 仅在显式配置协助流程注册；实际注册、权限过滤和本轮 advertised tools 才决定可调用能力，不能把此表当作全部启用的证明。动态 mcp__ 工具保留服务器真实描述。", "", "所有非 MCP 原生工具可经过同一个模型适配入口；每次工具集额外文本预算 24,000 字节。超出时保留完整原生描述和 schema，不截断 JSON、不丢工具。参数仅增加 description，类型、required、enum 和其他验证字段保持不变。", "", "| 宿主工具 | GPT 条件片段 | Claude 条件片段 | 其他模型条件片段 | 原生回退 |", "| --- | --- | --- | --- | --- |"]
    for name in names:
        families_count = [sum(fragment["family"] == family and fragment["status"] == "conditional" and fragment["kind"] in ("tool", "parameter") and (fragment["target"] == name or name in fragment.get('consumer_variants',{})) for fragment in fragments) for family in ("gpt", "claude", "generic")]
        tool_lines.append("| " + " | ".join(map(str, [name] + families_count + ["真实 Tool::description/input_schema；无适配或超预算均保留"])) + " |")
    tool_lines.extend(["", "PromptProtocol 将支持的 patch 子集、update_plan、字段别名和 verdict 转为原生建议方案，不直接执行。浏览器/文档资源按具体来源和真实能力准备；notes/history 适配为压缩交接。原生 schema、权限与沙箱继续控制实际调用，转换与参考文本均不授予权限。"])
    write("tool-coverage.md", "\n".join(tool_lines))

    consumer_lines = ["# 场景与消费者覆盖", "", "| 场景 | 真实消费位置 |", "| --- | --- |"]
    consumer_lines += ["| " + key + " | " + value + " |" for key, value in sorted(SCENARIOS.items())]
    consumer_lines += ["", "Configured Language 另由 runtime.rs 的 bind 提供真实配置值；通过公共场景选择和真实语言值绑定。主循环实际发送前核对默认前缀和工具描述，覆盖初始路由、Skill 模型覆盖和 fallback；自定义前缀不匹配时保持不变。Coordinator 保留宿主编排契约并叠加当前模型默认段。Worker 保留显式自定义配置，并对工具做最终模型选择。", "", "宿主专用消费者（Dream、建议、深度搜索、结构化记忆、hooks、MCP、后台通知、Agent authoring）保留本项目真实 JSON/schema/事件契约；上游不同协议不会覆盖这些契约。下面列出全工作区模型请求/系统提示入口候选，便于复核；这是静态候选清单，包含测试和辅助构造器，不等于逐条执行证明。", "", "| 文件 | 行 | 请求/提示入口 |", "| --- | --- | --- |"]
    sites = []
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        for number, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), 1):
            scoped = any(token in line for token in ('.generate_for_operation(', '.generate_stream_for_operation(', '.generate_text_batch_for_operation(', '.query_for_operation(', '.generate_for_phase('))
            assigned = re.search(r'\b\w+\.system_prompt\s*=(?!=)', line) is not None
            if scoped or assigned or "ModelRequest::new(" in line or ".with_system_prompt(" in line or "fn build_system_prompt(" in line:
                sites.append({"file": path.relative_to(ROOT).as_posix(), "line": number, "code": line.strip(),
                    "candidate_kind": "explicit_operation_call" if scoped else "system_prompt_assignment" if assigned else "request_or_system_prompt", "execution_verified_by_inventory": False})
                consumer_lines.append("| " + cell(sites[-1]["file"]) + " | " + str(number) + " | " + cell(line.strip()) + " |")
    write("consumer-coverage.md", "\n".join(consumer_lines))
    write("consumer-sites.json", json.dumps(sites, ensure_ascii=False, indent=2))
    native = []
    for path in sorted((ROOT / "crates").rglob("*")):
        if not path.is_file() or "builtin_prompts" in path.parts or "target" in path.parts or "node_modules" in path.parts:
            continue
        relative = path.relative_to(ROOT).as_posix()
        if path.suffix in (".md", ".txt", ".xml") and "prompt" in relative.lower():
            native.append({"file": relative, "line": 1, "symbol": "text asset", "sha256": hashlib.sha256(path.read_bytes()).hexdigest()})
        elif path.suffix == ".rs":
            for number, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), 1):
                match = re.search(r'\b(?:const|static)\s+([A-Z][A-Z0-9_]*(?:PROMPT|INSTRUCTIONS|SYSTEM)[A-Z0-9_]*)\s*:', line)
                if match:
                    native.append({"file": relative, "line": number, "symbol": match.group(1)})
    write("native-prompts.json", json.dumps(native, ensure_ascii=False, indent=2))
    native_lines = ["# 宿主提示词静态清单", "", "覆盖命名 PROMPT/INSTRUCTIONS/SYSTEM 常量及 prompt 目录文本资产；测试常量也可能在内。动态 format!、数据库/MCP/用户配置不可能仅靠文件名完整识别，应结合 consumer-sites.json 和原生工具表检查。此清单表示发现位置，不表示每条都重新改写或完成真实模型评测。", "", "| 文件 | 行 | 符号 |", "| --- | --- | --- |"]
    native_lines += ["| " + cell(entry["file"]) + " | " + str(entry["line"]) + " | " + entry["symbol"] + " |" for entry in native]
    write("native-prompts.md", "\n".join(native_lines))
    print(json.dumps({"total":len(entries), "counts":dict(counts), "families":families, "native_tool_names":len(names), "request_candidates":len(sites), "native_prompt_candidates":len(native)}, ensure_ascii=False))


if __name__ == "__main__":
    main()
