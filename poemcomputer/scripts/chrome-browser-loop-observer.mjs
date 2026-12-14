#!/usr/bin/env node
/*
 * Real Chrome browser-loop observer for PoemAI migration evidence.
 *
 * This script intentionally does not synthesize browser_loop=ok. It launches
 * or connects to a real Chrome/Chromium process, requires a real extension
 * directory, and waits for a real extension/native-host instrumentation trace
 * to be written by the external runner. If those inputs are unavailable it
 * writes a machine-readable blocked report and exits non-zero.
 */

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const env = process.env;

const outputPath = resolve(
  process.argv[2] ||
    env.POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON ||
    'target/chrome-observed-events.json',
);

const tracePath = env.POEM_CHROME_BROWSER_LOOP_TRACE_JSONL
  ? resolve(env.POEM_CHROME_BROWSER_LOOP_TRACE_JSONL)
  : undefined;

const blockedPath = env.POEM_CHROME_BROWSER_LOOP_BLOCKED_JSON
  ? resolve(env.POEM_CHROME_BROWSER_LOOP_BLOCKED_JSON)
  : outputPath.replace(/\.json$/i, '.blocked.json');

const runId = env.POEM_CHROME_BROWSER_LOOP_RUN_ID || `chrome-loop-${Date.now()}`;
const timeoutMs = parsePositiveInt(env.POEM_CHROME_BROWSER_LOOP_TIMEOUT_MS, 120_000);
const pollMs = parsePositiveInt(env.POEM_CHROME_BROWSER_LOOP_POLL_MS, 500);
const remoteDebuggingPort = parsePositiveInt(
  env.POEM_CHROME_REMOTE_DEBUGGING_PORT,
  9222,
);

const diagnostics = [];
const blockers = [];

function parsePositiveInt(raw, fallback) {
  if (!raw || !String(raw).trim()) return fallback;
  const parsed = Number.parseInt(String(raw), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

function jsonWrite(path, value) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`, 'utf8');
}

function block(reason, extra = {}) {
  blockers.push(reason);
  const report = {
    scenario: 'chrome_native_host_browser_loop',
    marker: 'browser_loop=blocked',
    contract_version: 1,
    runner_kind: 'real_chrome_extension_native_host_trace',
    real_chrome_process: false,
    verifier_command:
      'cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>',
    template: true,
    blocked: true,
    run_id: runId,
    platform: `${process.platform}-${process.arch}`,
    output_path: outputPath,
    trace_path: tracePath || '',
    blockers,
    diagnostics,
    required_env: [
      'POEM_CHROME_BROWSER_BINARY',
      'POEM_CHROME_EXTENSION_DIR',
      'POEM_CHROME_BROWSER_LOOP_TRACE_JSONL',
      'POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON',
    ],
    required_trace_events: [
      'browser_process',
      'extension_connected',
      'native_host_connected',
      'mcp_connected',
      'tabs_context',
      'tool_request',
      'tool_response',
      'notification',
      'mcp_disconnected',
    ],
    forbidden_substitutes: [
      'scripted frame-loop',
      'manifest-only check',
      'mock observed-events JSON',
      'browser_loop=ok echo without Chrome extension/native-host trace',
    ],
    ...extra,
  };
  jsonWrite(blockedPath, report);
  jsonWrite(outputPath, report);
  console.error(
    `browser_loop=blocked\nblocked_report=${blockedPath}\nreason=${reason}`,
  );
  process.exit(1);
}

function requireExistingFileOrDir(envName, kind) {
  const value = env[envName];
  if (!value || !value.trim()) {
    block(`missing_env:${envName}`);
  }
  const path = resolve(value);
  if (!existsSync(path)) {
    block(`missing_path:${envName}`, { missing_path: path });
  }
  const stats = statSync(path);
  if (kind === 'file' && !stats.isFile()) {
    block(`not_a_file:${envName}`, { invalid_path: path });
  }
  if (kind === 'dir' && !stats.isDirectory()) {
    block(`not_a_directory:${envName}`, { invalid_path: path });
  }
  return path;
}

function chromeArgs(extensionDir, userDataDir) {
  const args = [
    `--remote-debugging-port=${remoteDebuggingPort}`,
    `--user-data-dir=${userDataDir}`,
    `--disable-extensions-except=${extensionDir}`,
    `--load-extension=${extensionDir}`,
    '--no-first-run',
    '--no-default-browser-check',
    'about:blank',
  ];
  const extra = env.POEM_CHROME_BROWSER_ARGS;
  if (extra && extra.trim()) {
    args.push(...extra.trim().split(/\s+/));
  }
  return args;
}

async function waitForDevtools() {
  const endpoint = `http://127.0.0.1:${remoteDebuggingPort}/json/version`;
  const started = Date.now();
  let lastError = '';
  while (Date.now() - started < timeoutMs) {
    try {
      const response = await fetch(endpoint);
      if (response.ok) {
        const version = await response.json();
        diagnostics.push(`devtools_endpoint=${endpoint}`);
        diagnostics.push(`browser=${version.Browser || 'unknown'}`);
        return version;
      }
      lastError = `status:${response.status}`;
    } catch (error) {
      lastError = error.message;
    }
    await sleep(pollMs);
  }
  block('devtools_endpoint_unavailable', { endpoint, last_error: lastError });
}

function readTraceEvents(path) {
  if (!existsSync(path)) {
    return [];
  }
  const text = readFileSync(path, 'utf8');
  return text
    .split(/\r?\n/)
    .map(line => line.trim())
    .filter(Boolean)
    .map((line, index) => {
      try {
        return JSON.parse(line);
      } catch (error) {
        block('trace_jsonl_invalid', {
          trace_path: path,
          line: index + 1,
          error: error.message,
        });
      }
    });
}

function eventName(event) {
  return String(event.event || event.type || event.name || '').trim();
}

function findEvent(events, names) {
  return events.find(event => names.includes(eventName(event)));
}

function boolField(event, field, fallback = false) {
  const value = event?.[field];
  if (typeof value === 'boolean') return value;
  if (typeof value === 'string') {
    const normalized = value.trim().toLowerCase();
    if (normalized === 'true') return true;
    if (normalized === 'false') return false;
  }
  return fallback;
}

function requireTraceField(condition, field, event) {
  if (!condition) {
    block('trace_event_missing_required_field', {
      field,
      event: eventName(event),
      trace_path: tracePath || '',
    });
  }
}

function looksLikePlaceholder(value) {
  const normalized = String(value || '').trim().toLowerCase();
  if (!normalized) return true;
  return [
    '填入',
    'placeholder',
    'template',
    'mock',
    'fake',
    'synthetic',
    'scripted',
    'req-tabs',
  ].some(marker => normalized.includes(marker));
}

async function waitForTrace(path) {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    const events = readTraceEvents(path);
    const complete = [
      ['browser_process'],
      ['extension_connected'],
      ['native_host_connected'],
      ['mcp_connected', 'mcp_connected_event'],
      ['tabs_context', 'tabs_context_received'],
      ['tool_request'],
      ['tool_response'],
      ['notification'],
      ['mcp_disconnected', 'mcp_disconnected_event'],
    ].every(names => findEvent(events, names));
    if (complete) {
      diagnostics.push(`trace_events=${events.length}`);
      return events;
    }
    await sleep(pollMs);
  }
  block('trace_events_incomplete_or_missing', {
    trace_path: path,
    observed_event_names: readTraceEvents(path).map(eventName).filter(Boolean),
  });
}

function nonEmpty(value, fallback = '') {
  const text = value === undefined || value === null ? '' : String(value).trim();
  return text || fallback;
}

function numberAtLeast(value, fallback, minimum) {
  const parsed = Number(value);
  if (Number.isFinite(parsed) && parsed >= minimum) return parsed;
  return fallback;
}

function observedEventsFromTrace(events, browserVersion) {
  const browser = findEvent(events, ['browser_process']);
  const extension = findEvent(events, ['extension_connected']);
  const nativeHost = findEvent(events, ['native_host_connected']);
  const mcpConnected = findEvent(events, ['mcp_connected', 'mcp_connected_event']);
  const tabs = findEvent(events, ['tabs_context', 'tabs_context_received']);
  const request = findEvent(events, ['tool_request']);
  const response = findEvent(events, ['tool_response']);
  const notification = findEvent(events, ['notification']);
  const mcpDisconnected = findEvent(events, ['mcp_disconnected', 'mcp_disconnected_event']);

  const requestId = nonEmpty(request?.tool_request_id ?? request?.request_id ?? request?.id);
  const responseId = nonEmpty(response?.tool_response_id ?? response?.request_id ?? response?.id);
  const browserName = nonEmpty(browser?.browser_name, browserVersion.Browser || 'Chrome');
  const browserVersionText = nonEmpty(browser?.browser_version, browserVersion.Browser || 'unknown');
  const extensionId = nonEmpty(extension?.extension_id ?? env.POEM_CHROME_EXTENSION_ID);
  const tabsCount = numberAtLeast(tabs?.tabs_context_count ?? tabs?.count, 0, 1);
  const notificationMethod = nonEmpty(notification?.notification_method ?? notification?.method);

  requireTraceField(boolField(browser, 'browser_process', true), 'browser_process=true', browser);
  requireTraceField(browserName, 'browser_name', browser);
  requireTraceField(browserVersionText, 'browser_version', browser);
  requireTraceField(extensionId, 'extension_id', extension);
  requireTraceField(boolField(extension, 'extension_connected', true), 'extension_connected=true', extension);
  requireTraceField(boolField(nativeHost, 'native_host_connected', true), 'native_host_connected=true', nativeHost);
  requireTraceField(boolField(mcpConnected, 'mcp_connected_event', boolField(mcpConnected, 'mcp_connected', true)), 'mcp_connected_event=true', mcpConnected);
  requireTraceField(boolField(tabs, 'tabs_context_received', true), 'tabs_context_received=true', tabs);
  requireTraceField(tabsCount >= 1, 'tabs_context_count>=1', tabs);
  requireTraceField(boolField(request, 'tool_request_sent', true), 'tool_request_sent=true', request);
  requireTraceField(requestId, 'tool_request_id', request);
  requireTraceField(!looksLikePlaceholder(requestId), 'tool_request_id is real', request);
  requireTraceField(boolField(response, 'tool_response_received', true), 'tool_response_received=true', response);
  requireTraceField(responseId, 'tool_response_id', response);
  requireTraceField(responseId === requestId, 'tool_response_id matches tool_request_id', response);
  requireTraceField(!looksLikePlaceholder(responseId), 'tool_response_id is real', response);
  requireTraceField(boolField(notification, 'notification_received', true), 'notification_received=true', notification);
  requireTraceField(notificationMethod, 'notification_method', notification);
  requireTraceField(boolField(mcpDisconnected, 'mcp_disconnected_event', boolField(mcpDisconnected, 'mcp_disconnected', true)), 'mcp_disconnected_event=true', mcpDisconnected);

  return {
    contract_version: 1,
    runner_kind: 'real_chrome_extension_native_host_trace',
    real_chrome_process: true,
    verifier_command:
      'cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>',
    run_id: runId,
    observer_name: 'scripts/chrome-browser-loop-observer.mjs',
    trace_path: nonEmpty(tracePath),
    trace_event_count: events.length,
    required_trace_events_observed: true,
    browser_process: true,
    browser_name: browserName,
    browser_version: browserVersionText,
    extension_id: extensionId,
    extension_connected: true,
    native_host_connected: true,
    mcp_connected_event: true,
    tabs_context_received: true,
    tabs_context_count: tabsCount,
    tool_request_sent: true,
    tool_request_method: nonEmpty(
      request?.tool_request_method ?? request?.method,
      'tabs_context_mcp',
    ),
    tool_request_id: requestId,
    tool_response_received: true,
    tool_response_id: responseId,
    notification_received: true,
    notification_method: notificationMethod,
    mcp_disconnected_event: true,
    diagnostics: [
      ...diagnostics,
      `trace_path=${tracePath}`,
      'observed by scripts/chrome-browser-loop-observer.mjs',
    ],
  };
}

const browserBinary = requireExistingFileOrDir('POEM_CHROME_BROWSER_BINARY', 'file');
const extensionDir = requireExistingFileOrDir('POEM_CHROME_EXTENSION_DIR', 'dir');
const userDataDir = resolve(
  env.POEM_CHROME_USER_DATA_DIR || '.poemai/chrome-observer-profile',
);

if (!tracePath) {
  block('missing_env:POEM_CHROME_BROWSER_LOOP_TRACE_JSONL');
}

mkdirSync(userDataDir, { recursive: true });
mkdirSync(dirname(tracePath), { recursive: true });
mkdirSync(dirname(outputPath), { recursive: true });

const args = chromeArgs(extensionDir, userDataDir);
diagnostics.push(`browser_binary=${browserBinary}`);
diagnostics.push(`extension_dir=${extensionDir}`);
diagnostics.push(`user_data_dir=${userDataDir}`);
diagnostics.push(`remote_debugging_port=${remoteDebuggingPort}`);

const child = spawn(browserBinary, args, {
  detached: false,
  stdio: ['ignore', 'ignore', 'pipe'],
  windowsHide: true,
});

child.stderr.on('data', chunk => {
  const text = String(chunk).replace(/\s+/g, ' ').trim();
  if (text) diagnostics.push(`chrome_stderr=${text.slice(0, 300)}`);
});

child.on('error', error => {
  block('browser_spawn_failed', { error: error.message });
});

try {
  const browserVersion = await waitForDevtools();
  const traceEvents = await waitForTrace(tracePath);
  const observed = observedEventsFromTrace(traceEvents, browserVersion);

  const missing = [];
  if (!observed.extension_id) missing.push('extension_id');
  if (!observed.tool_request_id) missing.push('tool_request_id');
  if (observed.tool_request_method !== 'tabs_context_mcp') {
    missing.push('tool_request_method=tabs_context_mcp');
  }
  if (observed.tool_response_id !== observed.tool_request_id) {
    missing.push('tool_response_id equals tool_request_id');
  }
  if (!observed.notification_method) missing.push('notification_method');
  if (missing.length > 0) {
    block('observed_events_missing_required_fields', { missing });
  }

  jsonWrite(outputPath, observed);
  console.log(`observed_events=ok\nrun_id=${runId}\nobserved_events_json=${outputPath}`);
} finally {
  if (!env.POEM_CHROME_KEEP_BROWSER_OPEN && child.pid) {
    try {
      child.kill();
    } catch {
      // Best effort cleanup only.
    }
  }
}
