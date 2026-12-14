# Poem plugin host API

Use `poem-host.d.ts` for the `PoemHost` API and `HostMethod` identities. Include
this declaration file in your TypeScript project. The host injects `PoemHost`
into plugin pages; importing types does not create a host or grant permissions.

`host-contract.json` lists native methods, primary scopes, conditional secondary
scopes and task controls. Task controls are authorized against the original
request. Secondary permissions depend on the operation and resources; the native
permission dialog and current policy remain authoritative.

`host-call.schema.json` validates a plain `{method, params?}` call envelope. It
rejects unknown methods, non-object parameters and extra envelope fields. It
does not describe iframe transport fields such as channel/request identifiers.
These generated identities and the envelope schema do not describe complete
per-method parameter/result JSON schemas. Use the declaration signatures and
native validation for those shapes.

Chat management calls reject unknown business fields before task admission and
permission prompts. `chat.send` requires nonblank `sessionId` and `prompt`;
optional `model` and `apiProfileId` must be nonblank strings when supplied.
These text fields retain their exact values and have a 1,000,000 UTF-8 byte
limit. Omit optional routing fields instead of sending null. `chat.create`
accepts an omitted or null title; a supplied title and `chat.rename` title must
be nonblank and at most 200 characters. Session ownership and permissions are
checked separately by the native host.

`host-chat.schema.json` describes these 12 chat/workspace request and result
shapes, including session metadata and message/tool/process records. Session
`agent` and `working_directory` are present and nullable. `chat.open` and
`workspace.open` return `{id}`. Tool input/result values remain dynamic JSON;
message timestamps use native i64 values and may exceed JavaScript's safe
integer precision. The generator checks the native Session, Message and
ToolResult field inventories before emitting the public contracts.

`host-error.schema.json` describes the structured error DTO (not the JavaScript
`Error` instance). Error codes are generated from the native registry. An unknown
operation outcome must have `retryable: false`; inspect the task and affected
state before deciding whether to retry.

`host-settings.schema.json` covers the parameter shapes of `settings.read`,
`settings.describe` and `settings.patch`. Key-count and path-length bounds come
from native constants. `x-poem-maxUtf8Bytes` documents an additional native byte
limit that ordinary JSON Schema validators do not enforce. Setting values and
permission decisions still require native validation.
Its `$defs` also describe result shapes (selected settings, field metadata and
patch receipt). `host-contract.json` links each covered method to these parameter
and result definitions. Nested configuration values are intentionally dynamic;
these shapes do not assert that a setting update is valid or authorized.

After changing the native registry, run from the Rust workspace:

```powershell
node scripts/generate-plugin-sdk-contract.cjs
node scripts/generate-plugin-sdk-contract.cjs --check
```

Release builds check for drift. SDK distributions include this directory as
`host-api/`, taken from the same frozen source snapshot as the SDK binaries.

`tasks.status` and `tasks.cancel` require a `requestId`. Their parameter shapes
are generated in `host-call.schema.json` and linked from `host-contract.json`.
Native validation rejects unknown fields, empty or whitespace-only IDs, control
characters and IDs over 160 UTF-8 bytes before queue admission. The schema's
character length limit cannot enforce UTF-8 bytes or all native whitespace rules.
Persisted status reauthorization accepts `originalRequest: {method, params?}`;
the method must be a registered business method, and params must be an object.
The host still verifies ownership, content revision, original input hash and
current permissions. A matching shape never grants access or retries a mutation.
Task result envelope definitions are linked from `host-contract.json` and use
native registered status lists. Receipt business payloads remain method-specific;
parameter and result schemas for other methods are still incomplete. The general
call envelope does not validate all business inputs.

`host-mcp.schema.json` covers `mcp.list`, `mcp.connect`, `mcp.disconnect`
and `mcp.reconnect`. List accepts no business fields; the other three require
only `id`. Native admission rejects unknown fields before authorization and
execution. IDs retain their exact contents, must not be whitespace-only and
must fit 1,000,000 UTF-8 bytes. `x-poem-maxUtf8Bytes` describes the byte limit;
ordinary validators only enforce the character limit. `_requestId` belongs to
transport metadata and is removed before business-parameter validation.
All four return server lifecycle metadata. For plugin callers, `detail`,
`command` and `url` are always null: provider errors and connection settings
can contain credentials. Settings access uses its separate permission path.
Source and count fields retain their nullable shapes. Status and transport remain strings to
preserve runtime diagnostics. The generated result schema is guarded against
changes to the native `GuiMcpServer` fields. These shapes grant no permission.

The same file covers `mcp.resources.list`, `mcp.resources.templates`,
`mcp.resources.read`, `mcp.prompts.list` and `mcp.prompts.get`. Resource reads
require `uri`; prompt retrieval requires `name` and optionally `arguments`
with string values. There are at most 128 arguments, with keys limited to
512 UTF-8 bytes and values to 1,000,000 UTF-8 bytes. Empty argument values
are preserved. Unknown business fields fail before a provider is connected.
Resource result fields are explicitly nullable where emitted by the host.
Structured prompts preserve roles, multimodal content, metadata and unknown
content extensions while validating required fields of known content kinds.
Install/enable/remove aliases and other host methods still have separate
native authorization; they are not described by this schema.

Receipt retention is separate from operation success. A successful operation
whose JSON result exceeds the 256 KiB receipt limit reports
`completed_result_unavailable`, `resultAvailable: false` and
`outcomeUnknown: false`; its durable status remains succeeded. Query the affected
session or resource instead of repeating the mutation. Completion after a
cancellation or an uncertain delivery boundary reports
`cancelled_or_outcome_unknown`; the receipt does not cache a success payload,
and a duplicate request cannot execute the operation again within admission
retention. These receipt limits do not bound all original response allocations.


`host-tools.schema.json` covers `tools.list`, `tools.describe` and `tools.call`.
Inspection takes an empty parameter object; invocation requires `sessionId`
and `name`, and optionally an object `input`. Unknown envelope fields fail
native admission. The list belongs to the captured workspace, without starting
unconnected providers; describe reports discovery completeness and redacted
MCP lifecycle metadata. Dynamic tool schemas remain opaque JSON values here;
this envelope schema does not validate arbitrary nested tool arguments.
`structuredOutput` can be any JSON value. Returned context effects are marked
`applied: false`; callers must not assume model messages or tool permissions
have already changed the conversation. Shape validation grants no permission.


`host-storage.schema.json` covers public get/readVersioned/set/remove/compareAndSet.
Keys are exact 1–100 ASCII letters, digits, `.`, `_` or `-`; no trimming is
performed at public admission and `__host_` is reserved. Unknown envelope
fields are rejected before authorization. A missing `value` is invalid for
writes, while explicit JSON null is valid. CAS requires an exact revision
returned by readVersioned and either `value` (optional remove:false) or
remove:true without a value. Native UUID parsing and the encoded 1 MiB value
budget remain authoritative. Conflicts return applied:false; they do not
silently overwrite the current value. These contracts do not cover migration
methods or grant storage access.


`describe().pageLimits` advertises page persistence limits: 16 pages, 100
Unicode scalar values per nonblank title, 512 KiB UTF-8 per nonblank HTML and
1 MiB for the combined JSON-encoded page record, including revision metadata.
JSON escaping consumes this combined budget. Pages also share the plugin
storage namespace/global quota. Oversized updates leave existing pages intact.
Malformed current-revision page lists or duplicate IDs fail explicitly instead
of becoming an empty list. A different contribution revision remains separate.
Page methods reject unknown business fields before authorization; transport
request metadata is handled separately. These limits do not grant host.pages.


Chat cards and sidebar panels require sessionId and reject unknown fields. Optional card html/panelId accept string or null. A panel reference must belong to the same plugin/session. Restored records reject duplicate IDs and missing panel references. Combined JSON-encoded contributions have a 1 MiB per-session record budget, also subject to shared plugin storage quotas; failed checks preserve the previous record.


Migration changes must explicitly choose `{key, value}` (JSON null is valid) or `{key, remove:true}` without value. Missing value never means null. Unknown change/request business fields, duplicate/reserved/non-exact keys, malformed remove flags and encoded values over 1 MiB fail native admission before authorization. The SDK change union and migration UI follow this rule. Migration schemas remain separate from host-storage.schema.json.

Migration status/preview take no business parameters. Snapshot accepts only keys; duplicate/invalid/reserved keys fail. Recovery, backup restore and backup release accept only preview plus confirm:true. Unknown preview fields are rejected, and native current-preview/revision comparison still runs before authorization/commit. Transport correlation metadata is validated separately.


`host-migrations.schema.json` describes all seven storage.migrations methods and native result shapes. Preview responses emit journal_id:null when absent; approved preview input may omit this nullable field, matching native Option decoding. releaseBackup returns JSON null, not an unspecified void payload. Snapshot/status/preview convenience calls expose HostRequest correlation metadata and snapshot values are JSON. Native repeated change-key detection, encoded byte budgets, manifest target matching, current-preview checks and permission gates remain authoritative. Generated migration DTO field guards fail if native serialized structures change.

`host-pages.schema.json` distinguishes native HTML-bearing results from public iframe metadata results. Public pages.list/create/open results do not expose HTML; pages.remove returns null after projection. Native UTF-8 byte budgets remain authoritative.

### Chat slash commands

Plugin manifest inputs, including embedded plugin.json/plugin.toml files inside PVIX, are limited to 8 MiB of UTF-8 bytes; UTF-8 BOM is accepted. The separate pvix.json package descriptor retains a 1 MiB limit and also accepts UTF-8 BOM. Root JSON/TOML manifests, portable overlays and installed per-version manifest snapshots use capped file reads. Direct JSON/TOML parser entry points check the byte limit before parsing. Oversized manifests are reported as plugin diagnostics without hiding unrelated healthy plugins.

The command loader allows at most 256 commands, 1 MiB per source (including rendered metadata), 8 MiB combined source input, 8192 scan/path-validation entries and 32 nested directory levels. Default Markdown directories, declared paths and inline command sources share the loader budget. Reads are capped even if a file grows after admission; exceeding a limit returns an explicit error rather than partial commands.

Qualified command names have a 160-byte limit, including the plugin ID and colon. Use ASCII letters, digits, `_`, `-`, `.`, `@`, and nonempty colon-separated namespace segments. Metadata keys, generated Markdown names and runtime discovery share this validator. A plugin cannot declare names differing only by case, or collide between an inline command and a Markdown command; package resource validation reports these errors before admission.

Portable root manifests using `extensions` must declare `"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json"`. A missing marker is rejected with a remediation message before legacy manifest fallback, so extension commands/Skills/MCP cannot silently disappear. Legacy manifests with top-level commands and no extensions remain supported.

Declare commands in the plugin manifest (or provide Markdown files in commands/):

```json
{"commands":{"office":{"content":"Help the user with office documents. $ARGUMENTS","description":"Office workflow"}}}
```

Enabled, user-invocable plugin commands appear in the GUI slash menu without starting executables or MCP servers. `/office` resolves when unique; `/plugin-id:office` remains the canonical invocation. Conflicting short names are omitted and built-in commands take precedence. Invocation revalidates source authority and delegates the canonical command to the normal Skill query runtime, preserving argument expansion and permission/tool checks. File/manifest declarations are static workflows; runtime registration through PoemHost.commands is described below. JavaScript function callbacks are not command handlers.

To start a process-backed plugin when its command is explicitly invoked, declare
`activateMcp` with the plugin's local MCP server names. For a process runtime,
the generated local server name is `<plugin-name>-host`:

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
  "name": "office-suite",
  "version": "1.0.0",
  "extensions": {
    "com.poem": {
      "runtime": {"kind": "node", "protocol": "mcp", "entry": "server.js"},
      "commands": {
        "office": {
          "description": "Start Office and handle a document task",
          "content": "Use the Office plugin tools for this task: $ARGUMENTS",
          "activateMcp": ["office-suite-host"]
        }
      }
    }
  }
}
```

The catalog does not connect these servers. Explicit user invocation validates
every target first, connects through the existing workspace MCP controller, and
only then expands the workflow. Existing connections are reused. At most 16
unique local server names are accepted; names use ASCII letters, digits, `_`,
`-` or `.` and are limited to 128 bytes. Full server identities and targets in
another plugin are rejected. Missing or disabled targets fail before startup.
Startup observes cancellation and a shared startup deadline (query timeout,
or 30 seconds when unspecified). Source authority is rechecked after startup.
Tool execution still follows its normal permission rules. If a later server
fails, earlier connections may remain available for other users of the same
workspace; inspect their state before retrying. Model Skill invocation does
not activate these targets. Commands without activateMcp retain workflow-only
behavior. Runtime workflow registration uses PoemHost.commands; this manifest
declaration does not provide non-MCP executable command hooks.

GUI discovery and native query dispatch use the same command index. Names are ASCII case insensitive, including short names in CLI queries. Plugin IDs containing `@` are supported. Enabled user-invocable ordinary Skills reserve their names; plugins cannot intercept them through short aliases. Ambiguous plugin names are hidden from the menu and native dispatch reports a conflict instead of sending them to ordinary chat. Use the full plugin-qualified name to disambiguate short-name conflicts.

GUI, history-based CLI/TUI and non-interactive CLI queries share native preparation of canonical plugin commands before the first model request, retaining source bindings in expanded instructions. User-invoked commands enforce user-invocable while allowing disable-model-invocation workflows. Native command model/effort and allowed-tool modifiers enter the query loop through a native request field; models cannot select user invocation origin through Skill tool parameters. Unknown/disabled canonical plugin commands fail rather than silently falling back to ordinary chat. The GUI path excludes meta inputs and inputs with additional content blocks. Cancelled or initially timed-out commands cannot dispatch; ordinary chat retains its existing cancellation handling. Capturing-provider tests cover GUI and history-based query entry points, while core tests cover first-request model/effort and initial tool rules. Candidate 270 passed actual non-interactive CLI acceptance against a local Anthropic SSE fixture, including short/canonical expansion and disabled-command rejection. Actual WebView acceptance remains pending.

For `context: fork`, declared model and tool scope are sent to the child Agent. Fork results never add parent allowed-tool rules or override the parent model/effort. Expanded child prompt messages carry native Skill provenance through subagent context planning. Child requests carry a typed effort override, with Agent definition effort as fallback. Native child query construction applies it without changing the parent or global settings; an unrelated nested child does not inherit a temporary parent override. Model-created child task text is never promoted into a user slash-command invocation. A live child-worker revocation scenario remains pending; this is not proof of end-to-end child cancellation on plugin removal.

Command discovery is read-only: `${POEM_PLUGIN_DATA}` identifies a location without creating it. A writer must create the directory when authorized to use it. Fork's internal `bubble` mode maps to Ask at query admission and retains the inherited permission resolver. Source-bound child instructions are revalidated before subquery preparation, in addition to query-loop checks before model/tool dispatch. Native boundary tests do not establish immediate termination of an already-running external process.

GUI command selections carry a native binding containing the canonical command,
contribution revision, workspace, optional session ID and session generation.
Submission uses one query with this binding; the legacy execute-then-send path
does not execute plugin commands. Native dispatch rejects stale selections,
changed contributions, changed workspaces and replaced sessions before command
expansion. Rejection preserves the composer's input. A selection made in an
empty panel creates and binds a new conversation instead of using a backend
fallback conversation. Child Agents do not inherit a parent's command binding.
These identity checks grant no additional plugin permissions. Refresh the menu
after a rejected stale selection. Actual WebView acceptance remains pending.

### WASM tool activation

Building a chat tool catalog validates WASM contribution declarations without
compiling the module, reading requested environment values, creating grant
directories or starting a worker. Tool descriptions advertise declared
capabilities; actual paths and network policy are resolved at invocation.
The host's normal tool permission gates still apply. Argument admission and
source-authority checks precede activation. All tools from one plugin in the
same registry share a serialized lazy runtime. Activation checks the source
again before tool execution; failed activation is retained in that registry
and is not silently retried by another call using the same instance.
A newly constructed registry can attempt activation again. Read-only grants
still require their directories to exist when invoked. Invalid guest mappings
fail before directory creation. This does not establish OS-level filesystem,
network, CPU or memory isolation, or revoke an already-running process instantly.

Filesystem grant resolution is independent of declaration order: writable
directories are prepared before read grants are resolved, and read plus write
grants for the same directory/guest path merge into one writable preopen.
The complete declaration is checked for invalid syntax, unsupported grants and
conflicting guest-to-logical-source mappings before any directory is created.
Live network authorization also precedes filesystem preparation. Different
declared scopes or relative paths cannot claim the same guest path, even if a
filesystem alias currently resolves them to the same location. Filesystem I/O
failures during preparation can still leave already-created grant directories;
directory creation is not a multi-path filesystem transaction.

### Runtime workflow commands

Sandboxed plugin pages can create, list, update and unregister declarative
workflow commands through `PoemHost.commands`. The manifest must request the
independent `host.commands.manage` permission. Existing workspace contribution
grants do not grant this permission. Requests use the normal permission dialog,
leases, task receipts and source checks, including a check immediately before
commit. Resources are `command:<ASCII-lowercase-name>` for register/remove and
`commands:list` for aggregate listing. This keeps case-insensitive command
identity consistent with allow/deny rules and distinguishes the command named
`list` from listing every registered command.
Declare required host capabilities `method:commands.register` and
`scope:host.commands.manage` when the plugin depends on this API, so older hosts
report the missing contracts during compatibility checks.

```js
const entry = await PoemHost.commands.register({
  name: 'office',
  description: 'Handle an Office document task',
  content: 'Use the Office tools for this task: $ARGUMENTS',
  activateMcp: ['office-suite-host'] // optional, must name this plugin's server
});
const updated = await PoemHost.commands.register({
  ...entry.definition,
  content: 'Review the document before making these changes: $ARGUMENTS'
}, entry.revision);
const registered = await PoemHost.commands.list();
await PoemHost.commands.remove(updated.definition.name, updated.revision);
```

`host-commands.schema.json` describes the business parameters and results for
registration, listing and removal; `host-call.schema.json` references those
parameter definitions. Native UTF-8 byte limits, whitespace checks,
case-insensitive activation-name uniqueness, authorization and CAS remain
authoritative. Schema validation grants no permissions.

Omit expectedRevision only to create a new name; update and removal require
the current returned UUID revision. Concurrent/stale changes fail rather than
overwriting each other. A plugin cannot replace its manifest/file command.
Commands appear through the shared native GUI/CLI command catalog, using the
existing short-name collision rules and qualified names. Registration/removal
refreshes GUI catalogs. Stored definitions are scoped to the canonical workspace,
plugin source and package/receipt revision; package changes hide old records.
Changing/removing a command invalidates its cached invocation authority and
historical query bindings. Revoking registration permission blocks subsequent
management requests; it does not itself delete definitions previously created.
Disable the plugin or unregister a command to withdraw it.

Each source/workspace permits 64 runtime definitions, with a 512 KiB encoded
record limit, 64-byte local names, 64 KiB UTF-8 content per command and 500
description characters. The shared global-cache/plugin-commands-v1 store permits
256 source/workspace records. Definitions use atomic file replacement under a
cross-process lock. Discovery is read-only. The registry must reside outside
the writable workspace so workspace filesystem grants cannot edit it; relocate
the global cache if it is inside that workspace. This is host-owned operational
metadata, not OS-user tamper-proof storage. Runtime commands do not carry
JavaScript callbacks, executable paths or additional tool grants. Actual WebView
and multiwindow acceptance remain pending.

### Session panel and card result contracts

`host-contributions.schema.json` describes the eight `workspace.panels.*` and `chat.cards.*` methods. All require a `sessionId`; IDs contain 1–80 ASCII letters, digits, `_` or `-`. A plugin can keep at most 16 panels and 64 cards per session. Native UTF-8 and combined encoded storage budgets remain authoritative.

Lists return stored panel/card entries without ownership metadata. Create, rename, upsert and remove return the affected entry with `pluginId`, `sessionId`, `workspace` and `revision`. Optional card `html` and `panelId` accept `null`; stored card results always include both nullable fields. Removing a panel clears references from its cards. `workspace.panels.open` returns only `{id,title,sessionId}` after applying the UI result; the trusted native/task payload includes HTML and ownership metadata. The schema records both stages as `result` and `nativeResult`. These declarations grant no permissions or session access.

### Workspace actions and resource results

`host-workspace-resources.schema.json` covers action registration/list/remove/resolve, document previews, navigation and the public settings opener. Action results include native plugin/workspace/revision ownership and a required normalized description; removals return `null`. Resolution is available through `call('workspace.actions.resolve', {id,revision})`; no nonexistent helper is declared.

Document public results contain `{path,kind,revision,sessionId}`; the trusted native/task payload additionally contains document content and workspace. Navigation results retain canonical URL, mode and workspace. `navigation.open` with external mode is normalized to `navigation.external` before permission checks, and explicit `navigation.external` always forces external mode after validating its supplied mode. HTTP(S) URL parsing and embedded-credential rejection remain native checks. Public `openSettings` accepts the listed settings tabs and returns `null`; PluginFrame validates and applies this UI operation. No resource or action declaration grants access to its eventual target.

### Extension, Skill and Agent contracts

`host-extensions.schema.json` describes all 13 extension/Skill/Agent methods. Catalog results include recursive children, nullable metadata, preflight reports and diagnostics. Skill list source fields and loaded Skill source are always present and nullable. Skill loading returns content only; it does not apply the Skill to a conversation. Agent lists contain configuration metadata; running an Agent remains a separate tool request.

Skill/MCP install/remove/enable aliases supply their component kind during native normalization. Package-owned components must be managed through their owner package. Install results identify that package and retain the `next_query` apply boundary. Removal returns either `{result}` for packages or `{removed,backup}` for standalone files; enable returns `null`. Plugin and Skill-directory imports may omit the component ID, while individual Skill/MCP files require an ASCII component ID at runtime.

Native extension admission rejects unknown business fields and malformed optional kind/id values before task scheduling and authorization. Skill/MCP aliases inject their fixed kind and reject a caller-supplied kind. Filesystem-dependent import constraints, source ownership and permission checks remain native. Describing all 75 business methods does not establish runtime completeness, compatibility or GUI acceptance.


## UI slots (`ui.slots`)

A plugin decides where its components appear in Poem's windows. Declare them in the manifest;
Poem renders them in the host's own style and never runs plugin code inside the host UI.

```json
"ui": {
  "dialog": {"title": "Panel"},
  "slots": [{
    "slot": "message.actions", "type": "button", "id": "summarize", "icon": "sparkles", "order": 0,
    "label": {"zh-CN": "总结", "en-US": "Summarize"},
    "action": {"type": "plugin-request"}
  }]
}
```

| `slot` | Where | Context sent with `plugin-request` |
|---|---|---|
| `settings.api.sidebar.footer` | Model & Connections, left column bottom | – |
| `settings.nav.footer` | Settings window, navigation bottom | – |
| `rail.products` | Product rail, under Code/Design/Science | – |
| `rail.footer` | Product rail, beside theme/settings | – |
| `sidebar.toolbar` | Session sidebar, end of the top icon row | – |
| `sidebar.footer` | Session sidebar, above the account bubble | – |
| `input.toolbar` | Chat input, after the attach button | `sessionId` |
| `message.actions` | Under each message, after copy/branch/rewind | `sessionId`, `messageId`, `role` |

`type`: `button`. `icon`: `download upload plus refresh settings plug search folder sparkles code
palette flask message keyboard globe key`. `order`: -1000..1000. `id`: unique within the plugin.

`action`:
- `{"type":"plugin-request"}` – wakes the plugin process; it watches `slotRequest`
  (`{id, token, context}`) in its `settings.json` and publishes progress under `status`.
- `{"type":"open-dialog"}` – opens the plugin's `ui.dialog` page (requires `ui.dialog`).
- `{"type":"open-page"}` – opens the plugin's page (requires `ui.route` or `ui.entry`).
- `{"type":"open-external","url":"https://…"}` – opens a fixed http(s) link in the system browser (fixed in the manifest; `file:`/`javascript:` are rejected).
- `{"type":"open-settings","tab":"<tab id>"}` – opens a Settings tab.

Unknown slots, components, icons, actions or fields are rejected when the manifest is loaded.

## Process commands (`ui.commands`) and the host-call channel

`ui.commands` declares `/` commands that run in the plugin *process* (they are not expanded into a
model prompt). The chat input lists them as `/<plugin id>:<name>`. Submitting one wakes the process
with `slotRequest {id:"cmd:<name>", token, context:{sessionId, args}}` in `${PLUGIN_DATA}/settings.json`.

A process calls host methods (`chat.messages`, `tools.call`, `chat.append`, ...) by writing
`${PLUGIN_DATA}/host-requests/<id>.json` = `{"method","params"}` (write a `.tmp` file, then rename to
`.json`) and reading `${PLUGIN_DATA}/host-responses/<id>.json` = `{"ok":true,"result"}` or
`{"ok":false,"error":{code,message}}`. The host applies the same manifest scope check, user
authorization prompt, audit and cancellation as for pages. Limits: 2 MiB request, 8 MiB response,
8 in flight.

`chat.append {sessionId, text, tools?:[{name,input?,result?,success?}]}` (scope `host.chat.append`)
adds a message labelled with the plugin's name. It is shown in the chat but never replayed to the
model as its own reply, and is refused while a reply is being generated in that session.

## Taking part in ordinary chat (`ui.chatModes`)

```json
"ui": {"chatModes": ["observe"]}
```

The user chooses `off` (default), `observe` or `takeover` for each plugin in Settings → Plugins; the
plugin cannot change it (`chatMode`, `slotRequest` and `handledRequest` are rejected by
`pluginSettings.write`). A reinstall resets it to `off`.

- `observe`: after the built-in reply is saved the plugin gets `slotRequest {id:"chat:reply",
  context:{sessionId, userMessageId, assistantMessageId}}`. The notice carries ids only; read the
  text with `chat.messages` (needs `host.chat.read`).
- `takeover`: when the user sends a message the plugin is asked first, within 5 seconds, with
  `slotRequest {id:"chat:takeover", token, context:{sessionId, userMessageId, assistantMessageId, text}}`
  (`text` is cut at 8000 characters). Answer by publishing `status` in `settings.json` and **echo the
  request `token`**: `{"state":"claimed","token":<token>}` means the plugin writes the reply itself
  (`chat.append`, `chat.update`, `tools.call`) and the built-in model does not run;
  `{"state":"declined","token":<token>}` runs the built-in model at once. A status without the matching
  `token` is ignored. Silence, an error or a crash before claiming also run the built-in model, so a
  broken plugin never blocks chat. Only one plugin takes over at a time (the first by plugin id).
  Mobile and automated turns are never offered.

  After claiming, the plugin has 60 seconds to write its first character (`chat.append` with
  non-empty text; a streamed reply counts from its first piece). If nothing arrives, Poem asks the
  user whether to keep waiting or let the built-in model answer. Poem waits as long as the dialog is
  open, closes it if the plugin starts answering, and asks again after another 60 seconds if the user
  chose to keep waiting. While the turn is claimed, only the claiming plugin may write into the session.
  If the user chooses the built-in model, it answers the original message as normal.

`chat.update {sessionId, messageId, text, done?, tools?}` replaces the text of a message the same
plugin wrote with `chat.append` (for streaming). `done:false` keeps it marked as being written; if the
plugin stops, Poem marks it complete after 15 seconds.
