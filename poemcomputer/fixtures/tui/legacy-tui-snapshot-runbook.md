# Legacy TUI Snapshot Capture Runbook

Scenario: `tui_legacy_snapshot_capture`

This package is an external execution contract for the legacy Ink/React TUI. It
does not claim TUI 1:1 completion. It maps every missing Rust TUI gate to the
legacy source, scenario selector, output snapshot path, blocked behavior, and
collector/verifier commands needed to close the loop when a real legacy harness
exists.

## Required Assets

- Contract: `fixtures/tui/legacy-tui-snapshot-contract.json`
- Collector: `scripts/tui/collect-legacy-tui-snapshots.ps1`
- Audit table: `fixtures/tui/tui-1to1-audit.md`

## Plan-Only Check

Run without a legacy harness to validate the contract shape and produce a
blocked report:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/collect-legacy-tui-snapshots.ps1
```

Expected output:

```text
marker: tui_legacy_snapshot_capture=blocked
blocked: true
```

The blocked report is written under `target/tui-legacy-snapshots/` and lists
every planned selector. This is not passing 1:1 evidence.

## Real Legacy Capture

Each gate command in the contract must run a real legacy Ink/React harness. The
collector injects these env vars before invoking each command:

- `POEM_TUI_LEGACY_SNAPSHOT_OUT`: absolute output file to write
- `POEM_TUI_LEGACY_SOURCE`: absolute legacy source path for the gate
- `POEM_TUI_LEGACY_SCENARIO`: scenario selector, for example `repl.streaming_state`
- `POEM_TUI_LEGACY_UI`: UI selector, for example `REPL`
- `POEM_TUI_LEGACY_GATE`: gate selector, for example `gate.ink_wrapping_snapshot`
- `POEM_TUI_LEGACY_HARNESS_COMMAND`: optional real legacy renderer command. When
  set, the collector uses this command for every gate instead of the blocked
  placeholder command stored in the contract.
- `POEM_TUI_LEGACY_SCENARIO_MODULE`: TS/TSX module that exports
  `renderLegacyTuiScenario` or a default function. The module must construct the
  real legacy React/Ink element for the injected scenario; handwritten snapshot
  text is not accepted.
- `POEM_TUI_LEGACY_BUN_BINARY`: optional Bun executable override. If omitted,
  the bridge first tries `D:/Desktop/PoemAI/PoemAI/bin/bun.exe`, then `bun` on
  `PATH`.
- `POEM_TUI_LEGACY_COLUMNS`: optional fixed terminal width for
  `renderToAnsiString`/`renderToString`. If omitted, the bridge uses 80 columns.

The workspace provides a fail-closed bridge for the legacy static renderer:

```powershell
$env:POEM_TUI_LEGACY_HARNESS_COMMAND = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/invoke-legacy-tui-static-render.ps1"
$env:POEM_TUI_LEGACY_SCENARIO_MODULE = "D:\path\to\real-legacy-tui-scenario.tsx"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/collect-legacy-tui-snapshots.ps1 -RunLegacyHarness
```

`scripts/tui/invoke-legacy-tui-static-render.ps1` does not live in the TS source
tree and does not contain scenario snapshots. It writes a temporary bootstrap
under `target/tui-legacy-snapshots/`, runs Bun from the legacy project, imports
`D:/Desktop/PoemAI/PoemAI/src/utils/staticRender.tsx`, and calls
`renderToAnsiString` or `renderToString` against the React node returned by the
scenario module. The bridge writes the selected renderer export, render columns,
the actual renderer execution path, staticRender module path, scenario module
path, source byte counts, and a fenced ANSI body marker into the snapshot header
so the collector can distinguish a real staticRender materialization from
handwritten markdown. If the TS project, Bun runtime, legacy
`staticRender.tsx`, legacy source, or real scenario module is missing, it exits
blocked instead of writing evidence. It also rejects legacy config-gate error
frames instead of treating an error screen as UI parity evidence.

Run:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/collect-legacy-tui-snapshots.ps1 -RunLegacyHarness
```

Expected ok output after all selectors render real legacy snapshots:

```text
marker: tui_legacy_snapshot_capture=ok
blocked: false
```

Expected blocked output when any selector is missing, fails, writes an empty
snapshot, or writes forbidden substitute content:

```text
marker: tui_legacy_snapshot_capture=blocked
blocked: true
```

## Snapshot Proof Rules

Each materialized snapshot must be written by the legacy harness to
`POEM_TUI_LEGACY_SNAPSHOT_OUT`, be non-empty, include the requested
`POEM_TUI_LEGACY_SCENARIO`, include the legacy source path, declare
`legacy_renderer: Ink`, `legacy_renderer: React`, `legacy_renderer:
staticRender`, `legacy_renderer: renderToAnsiString`, or `legacy_renderer:
renderToString`, include `capture_kind: legacy_ink_render`, and avoid forbidden
substitutes such as Rust snapshots reused as legacy evidence or handwritten
markdown. The collector validates these rules before emitting
`tui_legacy_snapshot_capture=ok`.

When `scripts/tui/invoke-legacy-tui-static-render.ps1` is the harness command,
the collector additionally requires the staticRender bridge provenance group:
`scenario_module`, `scenario_module_bytes`, `legacy_static_render`,
`legacy_static_render_bytes`, `legacy_renderer_module`,
`legacy_renderer_export`, `legacy_renderer_execution`, `legacy_columns`,
`legacy_source_bytes`, `capture_body_format: fenced_ansi`, and a ```ansi fenced
body.

Every real snapshot must start with a small provenance header before the
captured frame text:

~~~text
scenario: <POEM_TUI_LEGACY_SCENARIO>
legacy_source: <absolute legacy source path from the contract>
legacy_renderer: staticRender/renderToAnsiString/renderToString or another legacy Ink/React renderer
capture_kind: legacy_ink_render
scenario_module: <real TS/TSX wrapper used by the staticRender bridge>
scenario_module_bytes: <non-zero byte size of scenario module>
legacy_static_render: D:/Desktop/PoemAI/PoemAI/src/utils/staticRender.tsx
legacy_static_render_bytes: <non-zero byte size of staticRender.tsx>
legacy_renderer_module: D:/Desktop/PoemAI/PoemAI/src/utils/staticRender.tsx
legacy_renderer_export: renderToAnsiString/renderToString
legacy_renderer_execution: renderToAnsiString/renderToString, optionally with +legacyInkFrameFallback when the legacy staticRender promise does not resolve before the audited timeout
legacy_columns: <positive integer terminal width>
legacy_source_bytes: <non-zero byte size of POEM_TUI_LEGACY_SOURCE>
capture_body_format: fenced_ansi

```ansi
<captured legacy Ink frame>
```
~~~

The header is mandatory because a non-empty text file is not enough evidence.
The collector rejects outputs that omit the legacy source path, omit the legacy
renderer, omit `capture_kind: legacy_ink_render`, contain `template:true`, or
look like reused Rust/audit fixtures.

## Minimal Gate Batch

One committed minimal scenario is already wired to the staticRender bridge:

- `AskUserQuestion:gate.result_message_snapshot`: renders the legacy
  `src/tools/AskUserQuestionTool/AskUserQuestionTool.tsx` result message via
  `fixtures/tui/legacy-scenarios/ask-user-question-result.tsx`. This scenario
  enables legacy config reads through `src/utils/config.ts`, calls the real
  legacy `AskUserQuestionTool.renderToolResultMessage(...)`, and lets
  `scripts/tui/invoke-legacy-tui-static-render.ps1` write the mandatory
  provenance header plus fenced ANSI body. It is not handwritten evidence.

The next viable batch should target these selectors because the legacy source
tree exposes `src/utils/staticRender.tsx`, which can capture a fixed-width Ink
frame once a real wrapper supplies the component state/providers:

- `REPL:gate.ink_wrapping_snapshot`: render `src/screens/REPL.tsx` at audited
  widths through the legacy Ink render path.
- `PromptInput:gate.footer_hint_fixture`: render
  `src/components/PromptInput/PromptInputFooter.tsx` with real settings,
  terminal-size, AppState, and prompt-overlay providers.
- `PermissionDialog:gate.shortcut_snapshot`: render
  `src/components/permissions/PermissionDialog.tsx` with the real shortcut
  hints/titleRight content and capture keyboard accept/reject flow evidence.
- `MessageList:gate.markdown_wrapping_snapshot`: render
  `src/components/messages/AssistantTextMessage.tsx` through the legacy
  `Markdown` component at fixed terminal widths.

Until those wrappers exist in the legacy project and write the mandatory
headers plus captured Ink output, these gates must remain blocked.

## Verifier Commands

Use the collector itself as the external package verifier:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/collect-legacy-tui-snapshots.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/collect-legacy-tui-snapshots.ps1 -RunLegacyHarness
```

Use the workspace audit to verify every blocked/missing TUI audit gate remains
bound to this contract and collector:

```powershell
cargo run -p xtask -- audit
```
