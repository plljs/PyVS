# Chrome Native Host Browser Loop Runbook

This runbook is the external execution package for `chrome_native_host_browser_loop`.
It does not prove a real Chrome pass by itself. A pass exists only when the
final evidence JSON contains `marker=browser_loop=ok`, contract version fields
below, and passes the verifier command.

## Required Env

Set these before running the final gate:

```powershell
$env:POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/chrome-browser-loop-final-gate.ps1"
$env:POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON = "target\chrome-browser-loop-real.json"
$env:POEM_CHROME_RUST_BINARY = "<absolute path to the real Rust CLI/native host binary used by this run>"
$env:POEM_CHROME_BROWSER_BINARY = "<absolute path to chrome.exe or chromium executable>"
$env:POEM_CHROME_EXTENSION_DIR = "<absolute path to the real Poem in Chrome extension directory>"
$env:POEM_CHROME_BROWSER_LOOP_TRACE_JSONL = "target\chrome-browser-loop-real.trace.jsonl"
$env:POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON = "target\chrome-observed-events.json"
```

Optional:

```powershell
$env:POEM_CHROME_BROWSER_LOOP_RUN_ID = "run-chrome-real-<date-or-ci-id>"
$env:POEM_CHROME_USER_DATA_DIR = ".poemai\chrome-observer-profile"
$env:POEM_CHROME_REMOTE_DEBUGGING_PORT = "9222"
$env:POEM_CHROME_BROWSER_LOOP_TIMEOUT_MS = "120000"
$env:POEM_CHROME_BROWSER_LOOP_POLL_MS = "500"
$env:POEM_CHROME_EXTENSION_ID = "fcoeoabgfenejglbffodgkkbkcdhcgfn"
$env:POEM_CHROME_BROWSER_ARGS = ""
$env:POEM_CHROME_KEEP_BROWSER_OPEN = ""
```

The final gate defaults `POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND` to:

```powershell
node scripts/chrome-browser-loop-observer.mjs "$env:POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON"
```

Run the standalone preflight before the final gate when preparing a real
browser environment:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures\e2e\chrome-native-host-browser-loop-final-gate.preflight.ps1
```

The preflight writes `target\chrome-native-host-browser-loop-final-gate.preflight.json`.
It is not success evidence. It must report `chrome_browser_loop_preflight=ok`
and `ready=true` before the final gate is expected to run; blocked reports
include the missing or placeholder env names that would otherwise fail inside
the wrapper.

The final gate then calls the strict xtask runner:

```powershell
cargo run -p xtask -- chrome-native-host-browser-loop-runner target\chrome-browser-loop-real.json "$env:POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON"
```

## Trace Schema

`POEM_CHROME_BROWSER_LOOP_TRACE_JSONL` must be JSONL written by the real
extension/native-host instrumentation. The observer accepts event names from
`event`, `type`, or `name`.

Required event names:

```text
browser_process
extension_connected
native_host_connected
mcp_connected
tabs_context
tool_request
tool_response
notification
mcp_disconnected
```

Required payload facts:

```text
browser_process=true, browser_name, browser_version
extension_connected=true, extension_id
native_host_connected=true
mcp_connected=true or mcp_connected_event=true
tabs_context_received=true, tabs_context_count>=1
tool_request_sent=true, tool_request_method=tabs_context_mcp, real tool_request_id
tool_response_received=true, tool_response_id equal to tool_request_id
notification_received=true, notification_method
mcp_disconnected=true or mcp_disconnected_event=true
```

Placeholder request IDs such as `req-tabs`, `mock`, `fake`, `template`,
`synthetic`, or `scripted` are rejected.

## Run

Run the final gate:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/chrome-browser-loop-final-gate.ps1
```

The final gate prepares the native-host install plan and then invokes the same
strict runner path. When debugging the wrapper itself, the equivalent direct
runner command is:

```powershell
cargo run -p xtask -- chrome-native-host-browser-loop-runner target\chrome-browser-loop-real.json target\chrome-observed-events.json
```

That direct runner still requires `POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND` to
run `scripts/chrome-browser-loop-observer.mjs` against a real Chrome trace; it
does not accept a scripted frame-loop or hand-written mock observed-events JSON.

Blocked behavior:

```text
exit code: non-zero
output contains: browser_loop=blocked
evidence marker: browser_loop=blocked
evidence contains: template=true, blocked=true
```

OK behavior:

```text
exit code: 0
output contains: browser_loop=ok
evidence marker: browser_loop=ok
evidence contains: contract_version=1
evidence contains: runner_kind=real_chrome_extension_native_host_trace
evidence contains: real_chrome_process=true
```

## Verify

Verify the final evidence:

```powershell
cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop target\chrome-browser-loop-real.json
```

The verifier output that is copied into migration JSONL must contain both the
generic verifier marker and the Chrome-specific strict summary:

```text
evidence_json=ok
chrome_browser_loop_evidence=ok
```

Then include it in full migration evidence:

```powershell
cargo run -p xtask -- full-migration-evidence .poemai\audit-evidence\full-migration-evidence-real.jsonl
cargo run -p xtask -- audit-migration .poemai\audit-evidence\full-migration-evidence-real.jsonl
```

Forbidden substitutes:

```text
scripted frame-loop
manifest-only check
mock observed-events JSON
browser_loop=ok echo without Chrome extension/native-host trace
generic evidence_json=ok without chrome_browser_loop_evidence=ok
```
