import React, { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { MessageItem } from './src/components/conversation/MessageItem';
import { useMessageStore, type Message, type ToolResult } from './src/stores/useMessageStore';
import { useConfigStore } from './src/stores/useConfigStore';
import { useSessionStore } from './src/stores/useSessionStore';
import { usePanelStore } from './src/stores/usePanelStore';
import { initializeI18n } from './src/i18n';
import { applyAppearance } from './src/utils/appearance';
import { collectFileChanges } from './src/utils/fileChanges';
import { explicitToolName } from './src/utils/toolPresentation';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

(window as any).__TAURI_INTERNALS__ = {
  invoke: async (command: string) => command === 'gui_load_locale' ? chinese : null,
};
useConfigStore.setState({ config: { language: 'zh-CN' } as any });
useSessionStore.setState({ currentSession: { id: 'history-fixture', title: '历史恢复' } as any });
await initializeI18n();
document.documentElement.classList.add('dark');
document.documentElement.dataset.theme = 'dark';
applyAppearance();

const checkpoint: ToolResult = { tool_use_id: 'old-edit', tool_name: '', success: true, status: 'complete',
  input: { file_path: 'D:/fixture/main.rs', old_string: 'old', new_string: 'new' },
  result: { filePath: 'D:/fixture/main.rs', originalFile: 'old\n', oldString: 'old', newString: 'new' } };
const initial: Message[] = [
  { id: 'channels', role: 'assistant', content: '已查询频道。', timestamp: 1, status: 'complete',
    tool_uses: [{ tool_use_id: 'channels-1', tool_name: '未记录工具名称', success: true, status: 'complete', input: {},
      result: { scope: 'native_durable_agent_channels', session_id: 'a32ace62-af1a-4a08-8a92-e142e72056a4', count: 1,
        channels: [], observation: 'durable AgentSpec subscriptions and validated historical post copies identify active/former members; archived marks channels with no active members; no historical posts or message bodies' } }] },
  // Older records can contain only process_items after tool-list deduplication.
  { id: 'edited', role: 'assistant', content: '文件已修改。', timestamp: 2, status: 'complete',
    process_items: [{ type: 'tool', tool: checkpoint }] },
];
const storageKey = 'poem-tool-history-regression';
if (!localStorage.getItem(storageKey)) localStorage.setItem(storageKey, JSON.stringify(initial));
const restore = () => useMessageStore.getState().setMessages(JSON.parse(localStorage.getItem(storageKey)!));
restore();

// Exercise the actual merge used for final assistant_message events.
const pending: Message = { id: 'merge', role: 'assistant', content: '', timestamp: 1, status: 'streaming' };
useMessageStore.setState({ messages: [pending] });
useMessageStore.getState().attachToolUseToMessage('merge', { ...checkpoint, tool_name: 'Edit', status: 'running' });
useMessageStore.getState().setMessageToolUses('merge', [{ ...checkpoint, tool_name: '', input: undefined }]);
const merged = useMessageStore.getState().messages[0].tool_uses![0];
usePanelStore.setState({ panels: [{ id: 'background', sessionId: 'other-session', title: '后台',
  messages: [pending], isQuerying: true, detached: false }] });
usePanelStore.getState().attachToolUseToPanelMessage('background', 'merge', { ...checkpoint, tool_name: 'Edit', status: 'running' });
usePanelStore.getState().setMessageToolUsesToPanelMessage('background', 'merge', [{ ...checkpoint, tool_name: '', input: undefined }]);
const background = usePanelStore.getState().panels[0].messages[0];
const assertions = {
  finalName: merged.tool_name, finalInput: (merged.input as any)?.file_path,
  backgroundName: background.tool_uses![0].tool_name, backgroundInput: (background.tool_uses![0].input as any)?.file_path,
  backgroundProcess: background.process_items?.filter(item => item.type === 'tool').length,
  restoredChanges: collectFileChanges([{ ...checkpoint, tool_name: explicitToolName('', checkpoint.input, checkpoint.result)! }]).length,
  unrelatedScope: explicitToolName('', {}, { scope: 'unrelated', channels: [] }) ?? null,
};
if (assertions.finalName !== 'Edit' || !assertions.finalInput || assertions.backgroundName !== 'Edit' || !assertions.backgroundInput || assertions.backgroundProcess !== 1 || assertions.restoredChanges !== 1 || assertions.unrelatedScope !== null) throw new Error(JSON.stringify(assertions));
restore();

function Harness() {
  const messages = useMessageStore(state => state.messages);
  const [opened, setOpened] = useState<unknown>(null);
  useEffect(() => {
    const listener = (event: Event) => setOpened((event as CustomEvent).detail);
    window.addEventListener('poemai:open-file-changes', listener);
    return () => window.removeEventListener('poemai:open-file-changes', listener);
  }, []);
  return <main style={{ maxWidth: 900, margin: 'auto', padding: 24, color: 'var(--color-text-primary)', background: 'var(--color-bg-main)', minHeight: '100vh' }}>
    <div className="flex gap-6 mb-4 text-sm">
      <button onClick={() => useMessageStore.getState().setMessages([])}>切换到空会话</button>
      <button onClick={restore}>恢复历史会话</button>
      <button onClick={() => location.reload()}>模拟页面重启</button>
      <button onClick={() => { document.documentElement.classList.toggle('dark'); document.documentElement.dataset.theme = document.documentElement.classList.contains('dark') ? 'dark' : 'light'; }}>切换主题</button>
    </div>
    <output data-testid="assertions">{JSON.stringify(assertions)}</output>
    {messages.map(message => <MessageItem key={message.id} message={message} sessionId="history-fixture" readOnly />)}
    <output data-testid="opened">{JSON.stringify(opened)}</output>
  </main>;
}
createRoot(document.getElementById('root')!).render(<Harness />);
