import { translateCurrent } from "../i18n";
import { isSessionSelectionSuperseded, isCurrentSessionSelection, nextSessionSelectionRevision } from '../utils/sessionSelection';
import { stampProcessStatus } from '../utils/processTiming';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { useMessageStore, Message, type ToolResult, appendWarningToMessage, appendThinkingToMessage, appendErrorThinkingToMessage, upsertToolUse, mergeMessageToolUses } from './useMessageStore';
import { useSessionStore } from './useSessionStore';

const panelSelectionRevisions = new Map<string, number>();

export interface Panel {
  id: string;
  sessionId: string | null;
  title: string;
  messages: Message[];
  isQuerying: boolean;
  detached: boolean;
}

interface PanelState {
  panels: Panel[];
  activePanelId: string;
  // 每个面板的宽度比例（用于手动调整大小）
  panelSizes: Record<string, number>;
  // 是否此窗口是"分离窗口"（拖出的会话窗口）
  isDetachedWindow: boolean;
  // 显式分屏：当前激活面板右侧的面板 ID（null = 不分屏，仅显示一个）
  splitPanelId: string | null;
  addPanel: (sessionId?: string | null) => string;
  removePanel: (panelId: string) => Promise<void>;
  dropPanel: (panelId: string) => Promise<void>; // 用于拖出窗口时完全移除面板
  activatePanel: (panelId: string, assertActive?:()=>void) => Promise<void>;
  reorderPanels: (draggedId: string, targetId: string) => void;
  movePanelToIndex: (panelId: string, index: number) => void; // 在可见标签中按索引移动（指针拖拽排序用）
  closeOtherPanels: (panelId: string) => Promise<void>;
  closeAllPanels: () => Promise<void>;
  openSession: (sessionId: string, assertActive?:()=>void) => Promise<void>;
  createSessionAndBindPanel: (title?: string, workingDirectory?: string | null) => Promise<string>;
  /** 确保会话在当前窗口有一个可见面板；启动/新建会话时复用空白面板。 */
  ensurePanelForSession: (sessionId: string) => Promise<void>;
  setPanelSession: (panelId: string, sessionId: string, activate?: boolean, assertActive?:()=>void) => Promise<void>;
  splitActivePanel: (sessionId?: string | null) => Promise<string>;
  setSplitPanel: (panelId: string | null) => void; // 显式开启/关闭分屏
  snapshotActive: () => void;
  setPanelMessages: (panelId: string, messages: Message[]) => void;
  setPanelQuerying: (panelId: string, isQuerying: boolean) => void;
  addPanelMessage: (panelId: string, message: Message) => void;
  updatePanelMessageContent: (panelId: string, messageId: string, content: string) => void;
  appendPanelMessageThinking: (panelId: string, messageId: string, thinking: string) => void;
  appendPanelMessageErrorThinking: (panelId: string, messageId: string, error: string) => void;
  appendPanelMessageWarning: (panelId: string, messageId: string, text: string) => void;
  setPanelMessageStatus: (panelId: string, messageId: string, status: string) => void;
  movePanelMessageContentToThinking: (panelId: string, messageId: string) => void;
  attachToolUseToPanelMessage: (panelId: string, messageId: string, toolUse: ToolResult) => void;
  setMessageToolUsesToPanelMessage: (panelId: string, messageId: string, toolUses: unknown[]) => void;
  clearPanelsForSession: (sessionId: string | null) => void;
  getActivePanel: () => Panel | undefined;
  getVisiblePanels: () => Panel[]; // 返回当前可见面板（激活 + 可选分屏）
  findPanelBySessionId: (sessionId: string | null | undefined) => Panel | undefined;
  forEventSession: (sessionId: string | null | undefined) => PanelAdapter;
  setPanelSize: (panelId: string, size: number) => void;
  setDetachedWindow: (v: boolean) => void;
  setPanelDetached: (panelId: string) => void;
}

export interface PanelAdapter {
  readonly messages: Message[];
  readonly isQuerying: boolean;
  addMessage(message: Message): void;
  updateMessageContent(id: string, content: string): void;
  setMessageStatus(id: string, status: string): void;
  appendMessageThinking(id: string, thinking: string): void;
  appendMessageErrorThinking(id: string, error: string): void;
  appendMessageWarning(id: string, text: string): void;
  moveMessageContentToThinking(id: string): void;
  attachToolUseToMessage(id: string, toolUse: unknown): void;
  setMessageToolUses(id: string, toolUses: unknown[]): void;
  startQuery(): void;
  endQuery(): void;
}

let panelCounter = 1;
const panelBindingInFlight = new Map<string, Promise<void>>();
const sessionCreationBindings = new Set<Promise<void>>();
function newPanelId(): string { return `panel-${panelCounter++}-${Date.now().toString(36)}`; }
function emptyPanel(id: string, sessionId: string | null, title: string): Panel {
  return { id, sessionId, title, messages: [], isQuerying: false, detached: false };
}

function mirrorToMessageStore(panel: Panel | undefined): void {
  if (!panel) return;
  // 面板切换不能直接 setState 覆盖消息，否则会跳过 TodoWrite 的会话级
  // 重算，任务栏会残留上一个会话的清单。先同步会话，再走统一恢复入口。
  useSessionStore.getState().setCurrentSessionById(panel.sessionId);
  useMessageStore.getState().replaceMessagesRaw(panel.messages);
  useMessageStore.setState({ isQuerying: panel.isQuerying });
}

let layoutRevision = 0;
const streaming = (panel: Panel) => panel.isQuerying || panel.messages.some(message => message.status === 'streaming' || message.status === 'pending');
async function commitPanelLayout(panels: Panel[], activePanelId: string, splitPanelId: string | null, assertActive?:()=>void): Promise<boolean> {
  assertActive?.();
  const intent = ++layoutRevision;
  const target = panels.find(panel => panel.id === activePanelId);
  const revision = await useSessionStore.getState().switchSessionBackend(target?.sessionId || null);
  assertActive?.();
  if (revision === null || intent !== layoutRevision || !isCurrentSessionSelection(revision)) return false;
  // Streaming writes that completed during selection must not be replaced by
  // an older layout snapshot. Preserve newly streaming closed panels hidden.
  snapshotActivePanel();
  const current = usePanelStore.getState().panels;
  const merged = panels.map(panel => ({ ...panel, ...(current.find(item => item.id === panel.id) || {}), detached: panel.detached }));
  for (const panel of current) if (!merged.some(item => item.id === panel.id) && streaming(panel)) merged.push({ ...panel, detached: true });
  usePanelStore.setState({ panels: merged, activePanelId, splitPanelId });
  mirrorToMessageStore(merged.find(panel => panel.id === activePanelId));
  return true;
}

// 不变式：当面板 X 处于 active，全局 messageStore 即 X 的实时视图；X.messages 为切走时的快照。
function snapshotActivePanel(): void {
  const s = usePanelStore.getState();
  const active = s.panels.find(p => p.id === s.activePanelId);
  if (active && !active.detached) {
    const ms = useMessageStore.getState();
    s.setPanelMessages(active.id, ms.messages);
    s.setPanelQuerying(active.id, ms.isQuerying);
  }
}

function flushPanelSessions(): void {
  snapshotActivePanel();
  const sessionIds = [...new Set(
    usePanelStore.getState().panels
      .map((panel) => panel.sessionId)
      .filter((id): id is string => Boolean(id)),
  )];
  // The backend also flushes in-memory query drafts. Do not block the panel
  // state transition, but start the durable write before removing the view.
  for (const sessionId of sessionIds) {
    void invoke('flush_session', { sessionId }).catch((error) => {
      console.warn('[panel-store] flush before panel close failed', { sessionId, error });
    });
  }
}

export const usePanelStore = create<PanelState>((set, get) => ({
  panels: [emptyPanel('panel-1', null, translateCurrent("ui.text.e6e6429b8c6f"))],
  activePanelId: 'panel-1',
  panelSizes: {},
  isDetachedWindow: false,
  splitPanelId: null, // null = 不分屏；否则为右侧面板 ID

  addPanel: (sessionId) => {
    ++layoutRevision;
    const id = newPanelId();
    const idx = get().panels.filter(p => !p.detached).length + 1;
    set(s => ({ panels: [...s.panels, emptyPanel(id, sessionId ?? null, translateCurrent("ui.text.1d0884fa8674", { p0: idx }))], activePanelId: id }));
    return id;
  },

  removePanel: async (panelId) => {
    flushPanelSessions();
    const state = get();
    const panel = state.panels.find(item => item.id === panelId);
    if (!panel) return;
    if (state.splitPanelId === panelId) { set({ splitPanelId: null }); return; }
    const remaining = state.panels.flatMap(item => item.id !== panelId ? [item] : streaming(item) ? [{ ...item, detached: true }] : []);
    let next = remaining.find(item => item.id === state.activePanelId && !item.detached);
    if (!next) next = remaining.find(item => !item.detached);
    if (!next) { next = emptyPanel(newPanelId(), null, translateCurrent("ui.text.e6e6429b8c6f")); remaining.unshift(next); }
    await commitPanelLayout(remaining, next.id, state.splitPanelId);
  },

  activatePanel: async (panelId,assertActive) => {
    assertActive?.();
    snapshotActivePanel();
    const state = get();
    if (!state.panels.some(panel => panel.id === panelId && !panel.detached)) return;
    const split = state.splitPanelId === panelId ? state.activePanelId : state.activePanelId === panelId ? state.splitPanelId : null;
    await commitPanelLayout(state.panels, panelId, split,assertActive);
  },

  reorderPanels: (draggedId, targetId) => set(state => {
    if (draggedId === targetId) return state;
    const from = state.panels.findIndex(p => p.id === draggedId);
    const to = state.panels.findIndex(p => p.id === targetId);
    if (from < 0 || to < 0) return state;
    const panels = [...state.panels];
    const [moved] = panels.splice(from, 1);
    panels.splice(to, 0, moved);
    return { panels };
  }),

  movePanelToIndex: (panelId, index) => set(state => {
    // 只在可见面板中进行排序（分离/隐藏面板保持在末尾，不进可见排序）
    const hidden = state.panels.filter(p => p.detached);
    const visible = state.panels.filter(p => !p.detached);
    const from = visible.findIndex(p => p.id === panelId);
    if (from < 0) return state;
    const arr = [...visible];
    const [moved] = arr.splice(from, 1);
    const clamped = Math.max(0, Math.min(index, arr.length));
    arr.splice(clamped, 0, moved);
    return { panels: [...arr, ...hidden] };
  }),

  closeOtherPanels: async (panelId) => {
    flushPanelSessions();
    const state = get();
    const target = state.panels.find(panel => panel.id === panelId);
    if (!target) return;
    const hidden = state.panels.filter(panel => panel.id !== panelId && (panel.detached || streaming(panel))).map(panel => ({ ...panel, detached: true }));
    await commitPanelLayout([{ ...target, detached: false }, ...hidden], panelId, null);
  },

  closeAllPanels: async () => {
    flushPanelSessions();
    const hidden = get().panels.filter(panel => panel.detached || streaming(panel)).map(panel => ({ ...panel, detached: true }));
    const fresh = emptyPanel(newPanelId(), null, translateCurrent("ui.text.e6e6429b8c6f"));
    await commitPanelLayout([fresh, ...hidden], fresh.id, null);
  },

  openSession: async (sessionId,assertActive) => {
    assertActive?.();
    const existing = get().panels.find(p => p.sessionId === sessionId && !p.detached);
    if (existing) { await get().activatePanel(existing.id,assertActive); return; }
    const detached = get().panels.find(p => p.sessionId === sessionId && p.detached);
    if (detached) {
      snapshotActivePanel();
      await commitPanelLayout(get().panels.map(panel => panel.id === detached.id ? { ...panel, detached: false } : panel), detached.id, null,assertActive);
      return;
    }
    const id = newPanelId();
    set(state => ({ panels: [...state.panels, emptyPanel(id, null, translateCurrent("ui.text.1d0884fa8674", { p0: state.panels.length + 1 }))] }));
    try { await get().setPanelSession(id, sessionId, true,assertActive); }
    catch (error) { set(state => ({ panels: state.panels.filter(panel => panel.id !== id) })); throw error; }
  },

  createSessionAndBindPanel: async (title, workingDirectory) => {
    let releaseBinding!: () => void;
    const binding = new Promise<void>(resolve => { releaseBinding = resolve; });
    sessionCreationBindings.add(binding);
    try {
      ++layoutRevision;
      snapshotActivePanel();
      const session = await useSessionStore.getState().createSession(title, workingDirectory);
      if (useSessionStore.getState().currentSession?.id === session.id) {
        snapshotActivePanel();
        const active = get().getActivePanel();
        if (active && !active.sessionId) {
          set(state => ({ panels: state.panels.map(panel => panel.id === active.id
            ? { ...panel, sessionId: session.id, title: session.title, messages: [], isQuerying: false } : panel) }));
        } else if (!get().panels.some(panel => panel.sessionId === session.id)) {
          const id = newPanelId();
          set(state => ({ panels: [...state.panels, emptyPanel(id, session.id, session.title)], activePanelId: id, splitPanelId: null }));
        }
        mirrorToMessageStore(get().getActivePanel());
      }
      return session.id;
    } finally { sessionCreationBindings.delete(binding); releaseBinding(); }
  },

  ensurePanelForSession: async (sessionId) => {
    if (sessionCreationBindings.size) {
      await Promise.all([...sessionCreationBindings]);
      if (useSessionStore.getState().currentSession?.id !== sessionId) return;
    }
    const pending = panelBindingInFlight.get(sessionId);
    if (pending) return pending;
    const binding = (async () => {
    const existing = get().panels.find(p => p.sessionId === sessionId && !p.detached);
    if (existing) {
      if (existing.id !== get().activePanelId) await get().activatePanel(existing.id);
      return;
    }

    // 启动时 store 先创建了一个 sessionId=null 的占位面板。
    // 将它绑定到当前会话，避免出现“会话已存在但标签仍是新对话”的孤儿状态。
    const active = get().panels.find(p => p.id === get().activePanelId && !p.detached);
    if (active && active.sessionId === null) {
      // 先写入映射再加载消息，避免会话创建回调和 currentSession effect
      // 同时执行时重复绑定同一个占位面板。
      set(s => ({
        panels: s.panels.map(p => p.id === active.id ? { ...p, sessionId } : p),
      }));
      await get().setPanelSession(active.id, sessionId);
      return;
    }

    await get().openSession(sessionId);
    })();
    panelBindingInFlight.set(sessionId, binding);
    try {
      await binding;
    } finally {
      if (panelBindingInFlight.get(sessionId) === binding) panelBindingInFlight.delete(sessionId);
    }
  },

  setPanelSession: async (panelId, sessionId, activate = false,assertActive) => {
    assertActive?.();
    ++layoutRevision;
    const intent = (panelSelectionRevisions.get(panelId) || 0) + 1;
    panelSelectionRevisions.set(panelId, intent);
    const revision = await nextSessionSelectionRevision();
    assertActive?.();
    if (panelSelectionRevisions.get(panelId) !== intent || !isCurrentSessionSelection(revision)) return;
    const cached = get().panels.find(p => p.id === panelId);
    let messages: Message[] | null = null;
    if (cached?.sessionId === sessionId && cached.isQuerying) { messages = cached.messages; }
    else {
      messages = await invoke<Message[]>('get_session_messages_by_id', { sessionId });
    }
    assertActive?.();
    if (!isCurrentSessionSelection(revision)) return;
    try {
      const session = await invoke<import('./useSessionStore').Session>('switch_session', { sessionId, selectionRevision: revision });
      assertActive?.();
      if (session?.id) useSessionStore.getState().rememberSession(session);
    }
    catch (error) { if (isSessionSelectionSuperseded(error)) return; throw error; }
    if (!isCurrentSessionSelection(revision)) return;
    snapshotActivePanel();
    const latest = get().panels.find(p => p.id === panelId);
    if (!latest || panelSelectionRevisions.get(panelId) !== intent || (get().activePanelId === panelId && !isCurrentSessionSelection(revision))) return;
    if (latest.sessionId === sessionId && latest.isQuerying) messages = latest.messages;
    if ((activate || get().activePanelId === panelId) && isCurrentSessionSelection(revision)) useSessionStore.getState().setCurrentSessionById(sessionId);
    set(s => ({ activePanelId: activate ? panelId : s.activePanelId, panels: s.panels.map(p => p.id === panelId ? { ...p, sessionId, messages: messages || [] } : p) }));
    if (isCurrentSessionSelection(revision)) mirrorToMessageStore(get().panels.find(p => p.id === get().activePanelId));
  },

  splitActivePanel: async (sessionId) => {
    snapshotActivePanel();
    const id = newPanelId();
    const state = get();
    const idx = state.panels.findIndex(p => p.id === state.activePanelId);
    const nextTitle = translateCurrent("ui.text.1d0884fa8674", { p0: state.panels.filter(p => !p.detached).length + 1 });
    const panels = [...state.panels.slice(0, idx + 1), emptyPanel(id, sessionId ?? null, nextTitle), ...state.panels.slice(idx + 1)];
    if (!await commitPanelLayout(panels, id, state.activePanelId)) throw new Error(translateCurrent("ui.text.bb3492149fd8"));
    return id;
  },

  snapshotActive: () => snapshotActivePanel(),

  setPanelMessages: (panelId, messages) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages } : p) })),
  setPanelQuerying: (panelId, isQuerying) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, isQuerying } : p) })),
  addPanelMessage: (panelId, message) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: [...p.messages, stampProcessStatus(message, message.status)] } : p) })),
  updatePanelMessageContent: (panelId, id, content) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id === id ? { ...m, content } : m) } : p) })),
  appendPanelMessageThinking: (panelId, id, thinking) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id === id ? appendThinkingToMessage(m, thinking) : m) } : p) })),
  appendPanelMessageErrorThinking: (panelId, id, error) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id === id ? appendErrorThinkingToMessage(m, error) : m) } : p) })),
  appendPanelMessageWarning: (panelId, id, text) => set(state => ({
    panels: state.panels.map(panel => panel.id === panelId ? { ...panel,
      messages: panel.messages.map(message => message.id === id ? appendWarningToMessage(message, text) : message),
    } : panel),
  })),
  setPanelMessageStatus: (panelId, id, status) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id === id ? stampProcessStatus(m, status) : m) } : p) })),
  movePanelMessageContentToThinking: (panelId, id) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id !== id || !m.content.trim() ? m : { ...m, thinking: m.thinking?.trim() ? `${m.thinking}\n\n${m.content}` : m.content, content: '' }) } : p) })),
  attachToolUseToPanelMessage: (panelId, id, toolUse) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id === id ? upsertToolUse(m, toolUse) : m) } : p) })),
  setMessageToolUsesToPanelMessage: (panelId, id, toolUses) => set(s => ({ panels: s.panels.map(p => p.id === panelId ? { ...p, messages: p.messages.map(m => m.id === id ? mergeMessageToolUses(m, toolUses as ToolResult[]) : m) } : p) })),
  clearPanelsForSession: (sessionId: string | null) => {
    ++layoutRevision;
    const state = get();
    for (const panel of state.panels) if (panel.sessionId === sessionId) panelSelectionRevisions.set(panel.id, (panelSelectionRevisions.get(panel.id) || 0) + 1);
    const activeCleared = state.panels.some(panel => panel.id === state.activePanelId && panel.sessionId === sessionId);
    set(s => ({ panels: s.panels.map(p => p.sessionId === sessionId ? { ...p, messages: [], sessionId: null, isQuerying: false } : p) }));
    if (activeCleared) { useMessageStore.getState().replaceMessagesRaw([]); useMessageStore.setState({ isQuerying: false }); }
  },
  getActivePanel: () => get().panels.find(p => p.id === get().activePanelId),
  findPanelBySessionId: (sessionId) => sessionId ? get().panels.find(p => p.sessionId === sessionId) : undefined,
  forEventSession: (sessionId): PanelAdapter => {
    const s = get();
    const panel = sessionId ? s.panels.find(p => p.sessionId === sessionId) : s.panels.find(p => p.id === s.activePanelId);
    if (sessionId && !panel) return makePanelAdapter('__unbound_session__');
    if (!panel) return makeMsgAdapter();
    // Timers retain this adapter across tab switches. Resolve its destination
    // for every access rather than capturing the currently active message store.
    const destination = (): PanelAdapter => {
      const state = usePanelStore.getState();
      if (!state.panels.some(item => item.id === panel.id && item.sessionId === panel.sessionId)) return makePanelAdapter('__unbound_session__');
      return state.activePanelId === panel.id && state.getActivePanel()?.sessionId === panel.sessionId
        ? makeMsgAdapter() : makePanelAdapter(panel.id);
    };
    return {
      get messages() { return destination().messages; },
      get isQuerying() { return destination().isQuerying; },
      addMessage: message => destination().addMessage(message),
      updateMessageContent: (id, content) => destination().updateMessageContent(id, content),
      setMessageStatus: (id, status) => destination().setMessageStatus(id, status),
      appendMessageThinking: (id, text) => destination().appendMessageThinking(id, text),
      appendMessageErrorThinking: (id, error) => destination().appendMessageErrorThinking(id, error),
      appendMessageWarning: (id, text) => destination().appendMessageWarning(id, text),
      moveMessageContentToThinking: id => destination().moveMessageContentToThinking(id),
      attachToolUseToMessage: (id, tool) => destination().attachToolUseToMessage(id, tool),
      setMessageToolUses: (id, tools) => destination().setMessageToolUses(id, tools),
      startQuery: () => destination().startQuery(),
      endQuery: () => destination().endQuery(),
    };
  },

  // 拖出窗口：完全删除面板（在主窗口），新窗口负责自行加载
  dropPanel: async (panelId) => {
    flushPanelSessions();
    const state = get();
    const remaining = state.panels.filter(panel => panel.id !== panelId);
    let next = remaining.find(panel => panel.id === state.activePanelId && !panel.detached) || remaining.find(panel => !panel.detached);
    if (!next) { next = emptyPanel(newPanelId(), null, translateCurrent("ui.text.e6e6429b8c6f")); remaining.unshift(next); }
    await commitPanelLayout(remaining, next.id, state.splitPanelId === panelId ? null : state.splitPanelId);
  },

  // 设置面板宽度比例（0-1）
  setPanelSize: (panelId, size) => {
    set(s => ({ panelSizes: { ...s.panelSizes, [panelId]: Math.min(1, Math.max(0.05, size)) } }));
  },

  // 标记当前窗口是分离窗口
  setDetachedWindow: (v) => set({ isDetachedWindow: v }),
  // 标记面板为已拖出（主窗口隐藏，新窗口接管）
  setPanelDetached: (panelId) => {
    set(s => ({
      panels: s.panels.map(p => p.id === panelId ? { ...p, detached: true } : p),
    }));
  },

  // 显式分屏：把指定面板放到激活面板的右侧（最多一个分屏）。null 表示取消分屏。
  setSplitPanel: (panelId) => {
    set(s => {
      if (!panelId || panelId === s.activePanelId) {
        return { splitPanelId: null };
      }
      const exists = s.panels.find(p => p.id === panelId && !p.detached);
      if (!exists) return s;
      return { splitPanelId: panelId };
    });
  },

  // 返回当前可见面板：[主面板, (可选的)分屏面板]
  getVisiblePanels: () => {
    const s = get();
    const active = s.panels.find(p => p.id === s.activePanelId);
    const split = s.splitPanelId ? s.panels.find(p => p.id === s.splitPanelId && !p.detached) : undefined;
    const visible: Panel[] = [];
    if (active) visible.push(active);
    if (split && split.id !== active?.id) visible.push(split);
    return visible;
  },
}));

function makeMsgAdapter(): PanelAdapter {
  const s = () => useMessageStore.getState();
  return {
    get messages() { return s().messages; },
    get isQuerying() { return s().isQuerying; },
    addMessage: (m) => s().addMessage(m),
    updateMessageContent: (id, c) => s().updateMessageContent(id, c),
    setMessageStatus: (id, st) => s().setMessageStatus(id, st),
    appendMessageThinking: (id, t) => s().appendMessageThinking(id, t),
    appendMessageErrorThinking: (id, e) => s().appendMessageErrorThinking(id, e),
    appendMessageWarning: (id, text) => s().appendMessageWarning(id, text),
    moveMessageContentToThinking: (id) => s().moveMessageContentToThinking(id),
    attachToolUseToMessage: (id, tu) => s().attachToolUseToMessage(id, tu as never),
    setMessageToolUses: (id, tus) => s().setMessageToolUses(id, tus as never),
    startQuery: () => s().startQuery(),
    endQuery: () => s().endQuery(),
  };
}

function makePanelAdapter(panelId: string): PanelAdapter {
  const s = () => usePanelStore.getState();
  return {
    get messages() { return s().panels.find(p => p.id === panelId)?.messages || []; },
    get isQuerying() { return s().panels.find(p => p.id === panelId)?.isQuerying || false; },
    addMessage: (m) => { s().addPanelMessage(panelId, m); },
    updateMessageContent: (id, c) => { s().updatePanelMessageContent(panelId, id, c); },
    setMessageStatus: (id, st) => { s().setPanelMessageStatus(panelId, id, st); },
    appendMessageThinking: (id, t) => { s().appendPanelMessageThinking(panelId, id, t); },
    appendMessageErrorThinking: (id, e) => { s().appendPanelMessageErrorThinking(panelId, id, e); },
    appendMessageWarning: (id, text) => { s().appendPanelMessageWarning(panelId, id, text); },
    moveMessageContentToThinking: (id) => { s().movePanelMessageContentToThinking(panelId, id); },
    attachToolUseToMessage: (id, tu) => { s().attachToolUseToPanelMessage(panelId, id, tu as ToolResult); },
    setMessageToolUses: (id, tus) => { s().setMessageToolUsesToPanelMessage(panelId, id, tus); },
    startQuery: () => { s().setPanelQuerying(panelId, true); },
    endQuery: () => { s().setPanelQuerying(panelId, false); },
  };
}
