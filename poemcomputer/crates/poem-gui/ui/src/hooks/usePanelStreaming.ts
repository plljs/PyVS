import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useRef } from 'react';
import { usePanelStore, type PanelAdapter } from '../stores/usePanelStore';
import { useMessageStore, type Message } from '../stores/useMessageStore';
import { useUIStore } from '../stores/useUIStore';
import { usePermissionStore } from '../stores/usePermissionStore';
import { useUsageStore } from '../stores/useUsageStore';
import { useConfigStore } from '../stores/useConfigStore';
import { useSessionStore } from '../stores/useSessionStore';
import { translate } from '../i18n';
import { formatInvokeError, isQueryCancellation } from '../utils/errors';
import { parseToolValue } from '../utils/toolValues';

export interface PanelStreamState {
  currentMessageId: string | null;
  queuedText: string;
  queuedThinking: string;
  flushTimer: ReturnType<typeof setTimeout> | null;
  completeAfterFlush: boolean;
  routeToThinking: boolean;
  toolNamesById: Record<string, string>;
}

/** 后端 `inputSummary` 缺失时，退回解析原始的 `input` JSON 字符串；解析不了就原样保留。 */
function parseToolInput(raw: unknown): unknown {
  if (typeof raw !== 'string' || !raw.trim()) return undefined;
  try { return JSON.parse(raw); } catch { return raw; }
}

/**
 * 多面板流式 hook。响应 query-event / permission-request 并路由到对应面板。
 * 关键修复：切换标签或关闭面板不再中断后台会话的 streaming 事件。
 */
export function usePanelStreaming() {
  const streamsRef = useRef<Record<string, PanelStreamState>>({});

  const getStream = (panelId: string): PanelStreamState => {
    if (!streamsRef.current[panelId]) {
      streamsRef.current[panelId] = {
        currentMessageId: null, queuedText: '', queuedThinking: '', flushTimer: null,
        completeAfterFlush: false, routeToThinking: false, toolNamesById: {},
      };
    }
    return streamsRef.current[panelId];
  };

  useEffect(() => {

    let unlistenQuery: (() => void) | null = null;
    let unlistenPerm: (() => void) | null = null;

    let disposed = false;
    const setup = async () => {
      unlistenQuery = await listen<unknown>('query-event', (event) => {
        handleQueryEvent(normalizePayload(event.payload), getStream, useConfigStore.getState().config?.language || 'en');
      });
      if (disposed) { unlistenQuery(); return; }
      unlistenPerm = await listen<unknown>('permission-request', (event) => {
        handlePermissionEvent(normalizePayload(event.payload), useConfigStore.getState().config?.language || 'en');
      });
    };

    void setup().then(() => { if (disposed) { unlistenQuery?.(); unlistenPerm?.(); } }).catch(console.error);
    return () => {

      disposed = true;
      unlistenQuery?.();
      unlistenPerm?.();
      Object.values(streamsRef.current).forEach(s => { if (s.flushTimer) clearTimeout(s.flushTimer); });
    };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return null;
}


// ── helpers ──────────────────────────────────────────────────────────────────

function ensureAssistantMessage(
  adapter: PanelAdapter,
  stream: PanelStreamState,
): string {
  if (stream.currentMessageId && adapter.messages.some(m => m.id === stream.currentMessageId)) {
    return stream.currentMessageId;
  }
  const pending = adapter.messages.filter(
    m => m.role === 'assistant' && (m.status === 'pending' || m.status === 'streaming'),
  ).pop();
  if (pending) { stream.currentMessageId = pending.id; return pending.id; }
  const id = crypto.randomUUID();
  stream.currentMessageId = id;
  adapter.addMessage({ id, role: 'assistant', content: '', timestamp: Date.now(), status: 'streaming' } as never);
  return id;
}

// 把 delta 合批：每 STREAM_FLUSH_MS 最多更新一次 store，而不是每个事件一次。
// 之前每个 token 都触发整条消息重渲染；合批后渲染次数降到约 20 次/秒。
const STREAM_FLUSH_MS = 50;

function drainQueued(adapter: PanelAdapter, stream: PanelStreamState) {
  const id = stream.currentMessageId;
  if (!id) { stream.queuedText = ''; stream.queuedThinking = ''; return; }
  // 思考文本先于正文入库，保持和事件到达顺序一致。
  if (stream.queuedThinking) {
    const thinking = stream.queuedThinking;
    stream.queuedThinking = '';
    adapter.appendMessageThinking(id, thinking);
  }
  if (stream.queuedText) {
    const text = stream.queuedText;
    stream.queuedText = '';
    const msg = adapter.messages.find(m => m.id === id);
    adapter.updateMessageContent(id, `${msg?.content || ''}${text}`);
  }
}

function scheduleFlush(
  adapter: PanelAdapter,
  stream: PanelStreamState,
) {
  if (stream.flushTimer) return;
  stream.flushTimer = setTimeout(() => {
    stream.flushTimer = null;
    const hadWork = Boolean(stream.queuedText || stream.queuedThinking);
    drainQueued(adapter, stream);
    if (!hadWork && stream.completeAfterFlush) finishResponse(adapter, stream);
  }, STREAM_FLUSH_MS);
}

function flushPending(adapter: PanelAdapter, stream: PanelStreamState) {
  if (stream.flushTimer) { clearTimeout(stream.flushTimer); stream.flushTimer = null; }
  drainQueued(adapter, stream);
}

function finishResponse(
  adapter: PanelAdapter,
  stream: PanelStreamState,
) {
  if (stream.flushTimer) { clearTimeout(stream.flushTimer); stream.flushTimer = null; }
  if (stream.currentMessageId) adapter.setMessageStatus(stream.currentMessageId, 'complete');
  adapter.endQuery();
  resetStream(stream);
}

function resetStream(stream: PanelStreamState) {
  stream.currentMessageId = null;
  stream.queuedText = '';
  stream.queuedThinking = '';
  stream.completeAfterFlush = false;
  stream.routeToThinking = false;
}

function normalizePayload(payload: unknown): Record<string, unknown> {
  if (!payload || typeof payload !== 'object') return { type: 'unknown', data: payload };
  const p = payload as Record<string, unknown>;
  const parsedData = typeof p.data === 'string' ? parseToolValue(p.data) : p.data;
  if (parsedData && typeof parsedData === 'object' && !Array.isArray(parsedData)) {
    return { ...parsedData, ...p, data: undefined };
  }
  return p;
}

function normalizeSessionId(v: unknown): string | null {
  const s = typeof v === 'string' ? v.trim() : '';
  if (!s || s === 'gui' || s === 'global') return null;
  return s;
}


// ── 从后端同步会话消息 ────────────────────────────────────────────────────────

const syncInFlight = new Map<string, Promise<void>>();
/** 本轮对话是从别处(手机)发起的会话 id;收尾时再对齐一次后端。电脑自己发起的不进来,避免多余读取。 */
const remoteTurns = new Set<string>();

/**
 * 手机(或其他进程)发起的对话:后端已经把用户消息和助手回复写进会话,但这个窗口的前端存储里没有。
 * 取回后端消息并按后端顺序并入;前端已有的消息(尤其是正在流式更新的助手气泡)保留本地版本,
 * 只追加缺少的,不打断正在显示的内容。活动面板写消息存储,后台面板写面板缓存。
 */
function syncSessionFromBackend(sessionId: string): Promise<void> {
  const running = syncInFlight.get(sessionId);
  if (running) return running;
  const task = (async () => {
    try {
      const remote = await invoke<Message[]>('get_session_messages_by_id', { sessionId });
      const panels = usePanelStore.getState();
      const panel = panels.panels.find(p => p.sessionId === sessionId);
      if (!panel) return; // 面板已切走:下次打开这个会话时会整体重新读取
      const isActive = panels.activePanelId === panel.id;
      const local: Message[] = isActive ? useMessageStore.getState().messages : panel.messages;
      const byId = new Map(local.map(m => [m.id, m]));
      const remoteIds = new Set((remote || []).map(m => m.id));
      const merged = [
        ...(remote || []).map(m => byId.get(m.id) ?? m),
        ...local.filter(m => !remoteIds.has(m.id)),
      ];
      if (merged.length === local.length && merged.every((m, i) => m === local[i])) return;
      if (isActive) {
        useMessageStore.getState().replaceMessagesRaw(merged);
      } else {
        usePanelStore.setState(st => ({ panels: st.panels.map(p => (p.id === panel.id ? { ...p, messages: merged } : p)) }));
      }
    } catch (error) {
      console.warn('[panel-stream] sync from backend failed', error);
    }
  })().finally(() => { syncInFlight.delete(sessionId); });
  syncInFlight.set(sessionId, task);
  return task;
}

// ── event handlers ───────────────────────────────────────────────────────────

function handleQueryEvent(
  payload: Record<string, unknown>,
  getStream: (panelId: string) => PanelStreamState,
  language: string,
) {
  const type = payload.type === 'error' && isQueryCancellation(payload) ? 'cancelled' : payload.type as string;
  if (!type || type === 'permission_evaluation') return;
  if (type === 'permission_response') {
    usePermissionStore.getState().resolvePermissionRequest(String(payload.toolUseId || payload.requestId || ''));
    return;
  }
  const sessionId = normalizeSessionId(payload.sessionId);
  const panelStore = usePanelStore.getState();
  const panel = sessionId
    ? panelStore.findPanelBySessionId(sessionId)
    : panelStore.getActivePanel();
  if (sessionId && !panel) {
    if (type === 'permission_request') handlePermissionEvent(payload, language);
    if (['started', 'finished', 'error', 'cancelled', 'assistant_message'].includes(type)) {
      void useSessionStore.getState().refreshSessions();
    }
    return; // History metadata must still update when this window has no bound panel.
  }
  const panelId = sessionId || panel?.id || panelStore.activePanelId;
  const adapter = panelStore.forEventSession(sessionId);
  const stream = getStream(panelId);

  switch (type) {
    case 'started': {
      // 后端的用户消息前端不认识 = 对话不是在这个窗口里发起的(手机发来的):同步过来才会显示
      const userId = typeof payload.userMessageId === 'string' ? payload.userMessageId : '';
      const knownHere = !userId || adapter.messages.some(m => m.id === userId);
      if (!knownHere && sessionId) {
        const backendAssistantId = String(payload.assistantMessageId || payload.messageId || '');
        if (backendAssistantId && !adapter.messages.some(m => m.id === backendAssistantId)) {
          adapter.addMessage({ id: backendAssistantId, role: 'assistant', content: '', timestamp: Date.now(), status: 'streaming' } as never);
          stream.currentMessageId = backendAssistantId;
        }
        remoteTurns.add(sessionId);
        void syncSessionFromBackend(sessionId);
      }
      adapter.startQuery();
      const id = ensureAssistantMessage(adapter, stream);
      if (id) adapter.setMessageStatus(id, 'streaming');
      // The backend persists the first user message and derives the title
      // before emitting started. Refresh now so the sidebar immediately shows
      // the renamed session instead of waiting for the final response.
      void useSessionStore.getState().refreshSessions();
      break;
    }
    case 'api_retry': {
      flushPending(adapter, stream);
      const id = ensureAssistantMessage(adapter, stream);
      const notice = typeof payload.message === 'string' ? payload.message : '';
      if (notice) adapter.appendMessageWarning(id, notice);
      adapter.setMessageStatus(id, 'streaming');
      break;
    }
    case 'query_status': {
      if (payload.message || payload.messageKey) {
        flushPending(adapter, stream);
        const id = ensureAssistantMessage(adapter, stream);
        const message = typeof payload.messageKey === 'string' ? translate(useConfigStore.getState().config?.language, payload.messageKey, (payload.params ?? {}) as Record<string, string | number>) : payload.message as string;
        if (id) adapter.appendMessageThinking(id, message);
      }
      break;
    }
    case 'content_delta': {
      const delta = payload.delta as string;
      if (!delta) break;
      if (stream.routeToThinking) {
        ensureAssistantMessage(adapter, stream);
        stream.queuedThinking += delta;
        scheduleFlush(adapter, stream);
      } else {
        ensureAssistantMessage(adapter, stream);
        stream.queuedText += delta;
        scheduleFlush(adapter, stream);
      }
      break;
    }
    case 'thinking_delta': {
      const thinking = payload.thinking as string;
      if (thinking) {
        ensureAssistantMessage(adapter, stream);
        stream.queuedThinking += thinking;
        scheduleFlush(adapter, stream);
      }
      break;
    }
    case 'tool_call': {
      flushPending(adapter, stream);
      const toolCall = (payload.toolCall || {}) as Record<string, string>;
      const id = ensureAssistantMessage(adapter, stream);
      stream.routeToThinking = true;
      if (toolCall.id && toolCall.name) stream.toolNamesById[toolCall.id] = toolCall.name;
      if (id) {
        adapter.moveMessageContentToThinking(id);
        adapter.attachToolUseToMessage(id, {
          tool_use_id: toolCall.id || `tool-${Date.now()}`,
          tool_name: toolCall.name || 'unknown',
          result: translate(language, 'stream.toolRunning'),
          success: true,
          status: 'running',
          input: toolCall.inputSummary ?? parseToolInput(toolCall.input),
        });
      }
      break;
    }
    case 'tool_result':
    case 'tool_failed': {
      flushPending(adapter, stream);
      const id = stream.currentMessageId;
      if (!id) break;
      const toolName = (payload.toolName as string)
        || (payload.toolUseId ? stream.toolNamesById[payload.toolUseId as string] : null)
        || 'unknown';
      const isError = type === 'tool_failed' || payload.isError === true;
      const detail = (payload.error || payload.content || '') as string;
      adapter.attachToolUseToMessage(id, {
        tool_use_id: payload.toolUseId as string,
        tool_name: toolName,
        result: detail,
        success: !isError,
        status: isError ? 'error' : 'complete',
        error: isError ? formatInvokeError({ detail }, language) : undefined,
        images: Array.isArray(payload.images) ? payload.images as string[] : undefined,
      });
      stream.routeToThinking = false;
      break;
    }
    case 'permission_request': {
      // Permission requests from MCP workers may carry a worker/session id
      // that is different from the visible panel. Handle them globally so
      // session routing cannot hide the confirmation modal.
      handlePermissionEvent(payload, language);
      break;
    }
    case 'assistant_message': {
      flushPending(adapter, stream);
      const msg = payload.message as Record<string, unknown> | undefined;
      const id = stream.currentMessageId;
      if (msg) {
        if (id && (msg.content as string)) {
          adapter.updateMessageContent(id, msg.content as string);
        }
        const toolUses = msg.tool_uses as unknown[];
        if (id && Array.isArray(toolUses) && toolUses.length) {
          adapter.setMessageToolUses(id, toolUses);
        }
      }
      if (id) adapter.setMessageStatus(id, 'complete');
      adapter.endQuery();
      void useSessionStore.getState().refreshSessions();
      resetStream(stream);
      break;
    }
    case 'finished': {
      flushPending(adapter, stream);
      if (stream.flushTimer) { clearTimeout(stream.flushTimer); stream.flushTimer = null; }
      const id = stream.currentMessageId;
      if (id) adapter.setMessageStatus(id, 'complete');
      adapter.endQuery();
      void useSessionStore.getState().refreshSessions();
      resetStream(stream);
      // 手机发起的对话在收尾时再对齐一次后端(中途漏掉的事件也能补上)
      if (sessionId && remoteTurns.delete(sessionId)) void syncSessionFromBackend(sessionId);
      break;
    }
    case 'error': {
      flushPending(adapter, stream);
      if (stream.flushTimer) { clearTimeout(stream.flushTimer); stream.flushTimer = null; }
      const msg = formatInvokeError(
        { detail: payload.message || payload.error, code: payload.code },
        language,
      );
      const id = stream.currentMessageId;
      if (id) {
        adapter.appendMessageErrorThinking(id, msg);
        adapter.setMessageStatus(id, 'error');
      }
      adapter.endQuery();
      void useSessionStore.getState().refreshSessions();
      resetStream(stream);
      break;
    }
    case 'cancelled': {
      flushPending(adapter, stream);
      if (stream.flushTimer) { clearTimeout(stream.flushTimer); stream.flushTimer = null; }
      const id = stream.currentMessageId;
      if (id) adapter.setMessageStatus(id, 'cancelled');
      adapter.endQuery();
      void useSessionStore.getState().refreshSessions();
      resetStream(stream);
      break;
    }
    case 'usage': {
      useUsageStore.getState().fetchUsageStats().catch(() => {});
      break;
    }
    default:
      break;
  }
}


function handlePermissionEvent(payload: Record<string, unknown>, _language: string) {
  if (payload.requiresInteraction !== true) return;
  usePermissionStore.getState().refreshPendingPermissions().then(() => {
    const requestId = (payload.requestId || payload.toolUseId || payload.id) as string;
    const queued = usePermissionStore.getState().requests.some(r => r.requestId === requestId);
    if (queued) {
      useUIStore.getState().setShowPermissionDialog(true);
      return;
    }
    // Protocol evaluation events are not proof of an interactive request.
    // Only the authoritative backend pending queue may create dialog entries.
  }).catch(error => console.warn('Failed to refresh permission queue', error));
}
