// Test entry only: render the production component with a deterministic native boundary.
import React from 'react';
import { createRoot } from 'react-dom/client';
import { SubagentWorkspace } from './src/components/layout/SubagentWorkspace';
import type { ChildAgentStatus } from './src/components/sidebar/SubagentTree';
import { initializeI18n } from './src/i18n';
import chinese from './src/locales/zh-CN.json';
import english from './src/locales/en-US.json';
import './src/index.css';

let agent: ChildAgentStatus;
let revision = 0;
const calls: { command: string; args: Record<string, unknown> }[] = [];
let heldCommand: string | undefined;
let release: ((error?: string) => void) | undefined;
let failure: { command: string; message: string } | undefined;
const root = createRoot(document.getElementById('test-root')!);

(window as any).__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  unregisterCallback: () => {},
  invoke: async (command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args: structuredClone(args) });
    if (command === heldCommand) {
      heldCommand = undefined;
      await new Promise<void>((resolve, reject) => { release = error => error ? reject(new Error(error)) : resolve(); });
    }
    if (command === failure?.command) {
      const message = failure.message; failure = undefined; throw new Error(message);
    }
    switch (command) {
      case 'gui_load_locale': return args.locale === 'en-US' ? english : chinese;
      case 'plugin:event|listen': return 1;
      case 'plugin:event|unlisten': return;
      case 'list_child_agents_for_session': return [structuredClone(agent)];
      case 'get_subagent_transcript': return { messages: [], events: [] };
      case 'interrupt_agent_worker': agent.status = 'waiting'; return;
      case 'resume_agent_worker': agent.status = 'running'; return;
      case 'continue_agent_worker': if (agent.status === 'completed') agent.status = 'running'; return;
      case 'stop_agent_worker': agent.status = 'stopped'; return;
      default: throw new Error(`Unexpected native command: ${command}`);
    }
  },
};
(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };

const render = (status = 'running', backgrounded = true) => {
  calls.length = 0; heldCommand = undefined; failure = undefined; release = undefined;
  agent = { id: 'reviewer', name: '审查 Agent', status, current_task: '核验协作链路', backgrounded, session_id: 'parent-a', output: 'RETAINED_RESULT' };
  root.render(<main style={{ height: '95vh', display: 'flex' }}><SubagentWorkspace key={++revision} parentSessionId="parent-a" initialAgent={{ ...agent }} onClose={() => {}} /></main>);
};
(window as any).subagentTest = {
  render,
  calls: () => structuredClone(calls),
  hold: (command: string) => { heldCommand = command; },
  settle: (error?: string) => { const settle = release; release = undefined; if (!settle) throw new Error('No pending native request'); settle(error); },
  fail: (command: string, message: string) => { failure = { command, message }; },
  state: () => structuredClone(agent),
};
await initializeI18n('zh-CN');
render();
