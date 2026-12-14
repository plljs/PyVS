import { notifyPluginsToolResult } from '../plugins/registry';
import type { PluginCommandBinding } from '../commands/slashCommands';
import { translateCurrent } from "../i18n";
import { stampProcessStatus } from '../utils/processTiming';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore } from './useConfigStore';
import { useSessionStore } from './useSessionStore';
import { usePanelStore } from './usePanelStore';
import { showInfo, showWarning } from '../utils/toast';
import { formatInvokeError, isQueryCancellation } from '../utils/errors';
import { translate } from '../i18n';
import { todoItemsFromToolUse, type TodoDisplayItem } from '../utils/todos';
import { toolValueRecords } from '../utils/toolValues';
import { explicitToolName, hasRecordedToolName as isSpecificToolName } from '../utils/toolPresentation';

export interface Message {
  id: string;
  role: string;
  content: string;
  content_blocks?: unknown[];
  timestamp: number;
  processStartedAt?: number;
  processFinishedAt?: number;
  status: string;
  thinking?: string;
  process_items?: ProcessItem[];
  tool_use?: ToolResult;          // 保留：单工具（向后兼容）
  tool_uses?: ToolResult[];       // Phase P2-K: 多工具调用结果数组
  /** Plugin id when a plugin wrote this message (shown as a label); absent for user / built-in model. */
  source?: string;
}

export interface ToolResult {
  tool_use_id?: string;
  tool_name: string;
  result: unknown;
  success: boolean;
  error?: string;
  status?: 'running' | 'complete' | 'error' | 'cancelled' | 'permission_requested' | 'permission_resolved';
  input?: unknown;
  progress?: string[];
  /** 工具返回的截图引用，形如 `插件id/文件名`；画面由 read_plugin_screenshot 按需读取。 */
  images?: string[];
}

export type TodoItem = TodoDisplayItem;

export type ProcessItem =
  | { type: 'text'; text: string }
  | { type: 'error'; text: string }
  | { type: 'warning'; text: string }
  | { type: 'tool'; tool: ToolResult };

// 防止两个调用者（键盘、斜杠命令或过期组件）同时通过异步 isQuerying 检查。
let sendInFlight = false;
let regenerationInFlight = false;

// The GUI launches MCP workers as bounded foreground turns so their real
// tool events stay visible in the current request. Keep the last MCP worker
// intent per session so a follow-up such as "齿数 20，模数 2" is routed back
// to the same specialist instead of falling through to a normal model query.
const lastAddressedAgentBySession = new Map<string, { agentName: string; task: string }>();

interface MessageState {
  messages: Message[];
  streamingMessage: Message | null;
  isQuerying: boolean;
  selectedMessage: Message | null;
  currentTodos: TodoItem[];
  todosBySessionId: Record<string, TodoItem[]>;

  // 操作
  loadMessages: () => Promise<void>;
  addMessage: (message: Message) => void;
  updateMessageContent: (id: string, content: string) => void;
  setMessageStatus: (id: string, status: string) => void;
  appendMessageThinking: (id: string, thinking: string) => void;
  appendMessageErrorThinking: (id: string, error: string) => void;
  appendMessageWarning: (id: string, text: string) => void;
  moveMessageContentToThinking: (id: string) => void;
  selectMessage: (message: Message | null) => void;
  clearMessages: () => Promise<void>;
  startQuery: () => void;
  endQuery: () => void;
  setStreamingContent: (content: string) => void;
  // Phase 1新增：统一消息管理
  sendMessage: (content: string, apiProfileId?: string, apiModel?: string, replayUser?: Message, pluginCommandBinding?: PluginCommandBinding) => Promise<void>;
  cancelQuery: () => Promise<void>;
  regenerateMessage: (messageId: string) => Promise<void>;
  resumeInterruptedQuery: (sessionId?: string) => Promise<boolean>;
  setMessages: (messages: Message[]) => void;
  replaceMessagesRaw: (messages: Message[]) => void;
  // Phase 2: 工具调用结果附加到消息
  attachToolUseToMessage: (assistantMessageId: string, toolUse: ToolResult) => void;
  setMessageToolUses: (assistantMessageId: string, toolUses: ToolResult[]) => void;
}

export const useMessageStore = create<MessageState>((set, get) => ({
  messages: [],
  streamingMessage: null,
  isQuerying: false,
  selectedMessage: null,
  currentTodos: [],
  todosBySessionId: {},

  loadMessages: async () => {
    const sessionId = useSessionStore.getState().currentSession?.id;
    const panelId = usePanelStore.getState().getActivePanel()?.id;
    const snapshot = get().messages;
    if (!sessionId || get().isQuerying) return;
    try {
      const messages = await invoke<Message[]>('get_session_messages_by_id', { sessionId });
      if (useSessionStore.getState().currentSession?.id !== sessionId
        || usePanelStore.getState().getActivePanel()?.id !== panelId
        || get().isQuerying || get().messages !== snapshot) return;
      get().replaceMessagesRaw(messages || []);
    } catch (error) {
      console.error('Failed to load messages:', error);
    }
  },

  addMessage: (message) => set((state) => ({
    messages: [...state.messages, stampProcessStatus(message, message.status)],
  })),

  updateMessageContent: (id, content) => set((state) => ({
    messages: state.messages.map((m) =>
      m.id === id ? { ...m, content } : m
    ),
  })),

  setMessageStatus: (id, status) => set((state) => ({
    messages: state.messages.map((m) =>
      m.id === id ? stampProcessStatus(m, status) : m
    ),
  })),

  appendMessageThinking: (id, thinking) => set((state) => ({
    messages: state.messages.map((m) =>
      m.id === id ? appendThinkingToMessage(m, thinking) : m
    ),
  })),

  appendMessageErrorThinking: (id, error) => set((state) => ({
    messages: state.messages.map((m) =>
      m.id === id ? appendErrorThinkingToMessage(m, error) : m
    ),
  })),

  appendMessageWarning: (id, text) => set((state) => ({
    messages: state.messages.map(message => message.id === id ? appendWarningToMessage(message, text) : message),
  })),

  moveMessageContentToThinking: (id) => set((state) => ({
    messages: state.messages.map((m) => {
      if (m.id !== id || !m.content.trim()) return m;
      const separator = m.thinking?.trim() ? '\n\n' : '';
      return {
        ...m,
        thinking: `${m.thinking || ''}${separator}${m.content}`,
        content: '',
        process_items: appendTextProcessItem(m.process_items, `${separator}${m.content}`),
      };
    }),
  })),

  selectMessage: (message) => set({ selectedMessage: message }),

  clearMessages: async () => {
    try {
      const sessionId = useSessionStore.getState().currentSession?.id;
      if (!sessionId) return;
      await invoke('clear_session_messages', { sessionId });
      if (useSessionStore.getState().currentSession?.id === sessionId) set({ messages: [], selectedMessage: null, currentTodos: [] });
    } catch (error) {
      console.error('Failed to clear messages:', error);
      throw error;
    }
  },

  startQuery: () => set({ isQuerying: true }),

  endQuery: () => set({ isQuerying: false, streamingMessage: null }),

  setStreamingContent: (content) => set((state) => ({
    streamingMessage: state.streamingMessage
      ? { ...state.streamingMessage, content }
      : null,
  })),

  // Phase 1: 统一消息管理 — sendMessage
  sendMessage: async (content, apiProfileId, apiModel, replayUser, pluginCommandBinding) => {
    if (sendInFlight || get().isQuerying || (regenerationInFlight && !replayUser)) {
      console.warn('[message-store] sendMessage:rejected already querying');
      showWarning(translate(useConfigStore.getState().config?.language, 'gui.query.alreadyRunning'));
      if (pluginCommandBinding) throw new Error('A query is already running; plugin command was not submitted');
      return;
    }
    sendInFlight = true;
    set({ isQuerying: true });
    console.info('[message-store] sendMessage:start', {
      contentLength: content.length,
      isQuerying: get().isQuerying,
      currentSessionId: useSessionStore.getState().currentSession?.id || null,
    });
    let sessionIdForMessage: string;
    try {
        if (pluginCommandBinding && !pluginCommandBinding.sessionId) {
          if (usePanelStore.getState().getActivePanel()?.sessionId) throw new Error('Session changed; refresh the plugin command menu');
          sessionIdForMessage = await usePanelStore.getState().createSessionAndBindPanel();
        } else {
          sessionIdForMessage = await ensureCurrentSession();
        }
      if (pluginCommandBinding?.sessionId && pluginCommandBinding.sessionId !== sessionIdForMessage) {
        throw new Error('Session changed before plugin command dispatch; refresh the command menu');
      }
      if (useSessionStore.getState().currentSession?.id !== sessionIdForMessage) throw new Error(translateCurrent("ui.text.c5dbbb19dc96"));
    } catch (error) {
      sendInFlight = false;
      set({ isQuerying: false, streamingMessage: null });
      showWarning(formatInvokeError(error));
      throw error;
    }
    console.info('[message-store] ensureCurrentSession:done', {
      currentSessionId: useSessionStore.getState().currentSession?.id || null,
    });
    const target = usePanelStore.getState().forEventSession(sessionIdForMessage);
    const setForSession = (update: (state: MessageState) => Partial<MessageState>) => {
      const panels = usePanelStore.getState();
      const panel = panels.findPanelBySessionId(sessionIdForMessage);
      if (!panel) return;
      if (panels.getActivePanel()?.id === panel.id) { set(update); return; }
      const patch = update({ ...get(), messages: panel.messages, isQuerying: panel.isQuerying });
      if (patch.messages) panels.setPanelMessages(panel.id, patch.messages);
      if (patch.isQuerying !== undefined) panels.setPanelQuerying(panel.id, patch.isQuerying);
    };
    const agentDispatch = parseLeadingAgentMention(content);

    const userMessage: Message = replayUser || {
      id: crypto.randomUUID(),
      role: 'user',
      content,
      timestamp: Date.now(),
      status: 'complete',
    };
    setForSession((state) => ({
      messages: state.messages.some(message => message.id === userMessage.id) ? state.messages : [...state.messages, userMessage],
      isQuerying: true,
      currentTodos: [],
      todosBySessionId: sessionIdForMessage
        ? { ...state.todosBySessionId, [sessionIdForMessage]: [] }
        : state.todosBySessionId,
    }));
    console.debug('[message-store] user message added', {
      id: userMessage.id,
      messageCount: useMessageStore.getState().messages.length,
    });

    const assistantMessage: Message = {
      id: crypto.randomUUID(),
      role: 'assistant',
      content: '',
      timestamp: Date.now(),
      status: 'pending',
      processStartedAt: Date.now(),
    };
    setForSession((state) => ({
      messages: [...state.messages, assistantMessage],
    }));
    console.debug('[message-store] assistant placeholder added', {
      id: assistantMessage.id,
      messageCount: useMessageStore.getState().messages.length,
    });

    const responseWatchdog = window.setTimeout(() => {
      const current = target.messages.find((m) => m.id === assistantMessage.id);
      if (current && (current.status === 'pending' || current.status === 'streaming') && !current.content && !current.thinking?.trim()) {
        console.warn('[message-store] response watchdog fired', {
          assistantMessageId: assistantMessage.id,
          status: current.status,
        });
        setForSession((state) => ({
          messages: state.messages.map((m) =>
            m.id === assistantMessage.id
              ? {
                  ...m,
                  content: translate(useConfigStore.getState().config?.language, 'hooks.streaming.waitingForBackend'),
                  status: 'streaming',
                  thinking: translate(useConfigStore.getState().config?.language, 'hooks.streaming.waitingForBackendWithCheck'),
                }
              : m
          ),
        }));
      }
    }, 8000);

    let dispatchParentPersisted = false;
    try {
      const followUp = !agentDispatch && sessionIdForMessage
        ? lastAddressedAgentBySession.get(sessionIdForMessage) || recoverAddressedAgent(target.messages.slice(0, -2))
        : undefined;
      const effectiveDispatch = agentDispatch || (followUp
        ? {
            agentName: followUp.agentName,
            task: buildAgentFollowUp(target.messages.slice(0, -2), content),
          }
        : undefined);
      const addressedAgent = effectiveDispatch && useConfigStore.getState().config?.agents.find(
        (candidate) => candidate.name === effectiveDispatch.agentName || candidate.id === effectiveDispatch.agentName,
      );
      const mcpAgentId = addressedAgent?.id.startsWith('builtin-mcp-')
        ? addressedAgent.id
        : effectiveDispatch?.agentName.startsWith('builtin-mcp-') ? effectiveDispatch.agentName : undefined;
      // MCP runs in the current query so history, cancellation, permissions and
      // compaction use the same lifecycle. Backend preflight owns activation.
      const queryPrompt = mcpAgentId && effectiveDispatch
        ? `@${mcpAgentId} ${effectiveDispatch.task}` : content;
      if (mcpAgentId && sessionIdForMessage && effectiveDispatch) {
        lastAddressedAgentBySession.set(sessionIdForMessage, {
          agentName: mcpAgentId, task: followUp?.task || agentDispatch?.task || content,
        });
      }
      if (effectiveDispatch && !mcpAgentId) {
        console.info('[message-store] agent dispatch detected', effectiveDispatch);
        if (sessionIdForMessage) {
          await invoke('upsert_dispatch_messages', { sessionId: sessionIdForMessage, messages: [userMessage, assistantMessage] });
          dispatchParentPersisted = true;
        }
        const dispatched = await maybeLaunchMentionedAgent(effectiveDispatch.agentName, effectiveDispatch.task, sessionIdForMessage);
        if (dispatched) {
          const selectedAgent = useConfigStore.getState().config?.agents.find(
            (candidate) => candidate.enabled && (candidate.name === effectiveDispatch.agentName || candidate.id === effectiveDispatch.agentName),
          );
          if (selectedAgent && sessionIdForMessage) {
            lastAddressedAgentBySession.set(sessionIdForMessage, {
              agentName: selectedAgent.id,
              task: followUp?.task || agentDispatch?.task || content,
            });
          }
          window.clearTimeout(responseWatchdog);
          setForSession((state) => ({
            messages: state.messages.map((m) =>
              m.id === assistantMessage.id
                ? {
                    ...m,
                    content: translate(useConfigStore.getState().config?.language, 'agent.dispatched', { name: effectiveDispatch.agentName }),
                    status: 'streaming',
                    thinking: translate(useConfigStore.getState().config?.language, 'hooks.streaming.waitingForBackend'),
                  }
                : m
            ),
          }));
          const result = await waitForMentionedAgent(dispatched);
          if (sessionIdForMessage) await invoke('upsert_dispatch_messages', { sessionId: sessionIdForMessage, messages: [{ ...assistantMessage, content: result.content, status: result.failed ? 'error' : 'complete' }] });
          setForSession((state) => ({
            messages: state.messages.map((m) =>
              m.id === assistantMessage.id
                ? { ...m, content: result.content, status: result.failed ? 'error' : 'complete', processFinishedAt: Date.now(), thinking: undefined }
                : m
            ),
            isQuerying: false,
            streamingMessage: null,
          }));
          sendInFlight = false;
          return;
        }
      }
    console.info('[message-store] invoke process_query:start', {
      assistantMessageId: assistantMessage.id,
      currentSessionId: sessionIdForMessage || null,
    });
      const response = await invoke<string>('process_query', {
        pluginCommandBinding: pluginCommandBinding || null,
        prompt: queryPrompt,
        // 会话 ID 必须使用发送开始时捕获的快照。
        // 用户在流式请求期间切换标签时，全局 currentSession 会变化，
        // 重新读取它会把请求错误地发送到另一个会话。
        sessionId: sessionIdForMessage || null,
        userMessageId: userMessage.id,
        assistantMessageId: assistantMessage.id,
        apiProfileId: apiProfileId || null,
        apiModel: apiModel || null,
      });
      console.info('[message-store] invoke process_query:resolved', {
        assistantMessageId: assistantMessage.id,
        responseLength: response?.length || 0,
      });
      window.clearTimeout(responseWatchdog);
      setForSession((state) => ({
        messages: state.messages.map((m) =>
          m.id === assistantMessage.id && (m.status === 'pending' || m.status === 'streaming')
            ? {
                ...m,
                content: m.content || response || translate(useConfigStore.getState().config?.language, 'stream.responseReceived'),
                status: 'complete',
                processFinishedAt: Date.now(),
              }
            : m
        ),
        isQuerying: false,
        streamingMessage: null,
      }));
    } catch (error) {
      window.clearTimeout(responseWatchdog);
      console.error('[message-store] invoke process_query:failed', error);
      const language = useConfigStore.getState().config?.language;
      const message = formatInvokeError(error, language);
      const cancelled = isQueryCancellation(error);
      if (dispatchParentPersisted && sessionIdForMessage) {
        await invoke('upsert_dispatch_messages', { sessionId: sessionIdForMessage, messages: [{ ...assistantMessage, content: message, status: cancelled ? 'cancelled' : 'error' }] }).catch(persistError => console.error('[agent-parent] failed to save error', persistError));
      }
      setForSession((state) => ({
        messages: state.messages.map((m) =>
          m.id === assistantMessage.id
            ? cancelled
              ? stampProcessStatus(m, 'cancelled')
              : appendErrorThinkingToMessage(stampProcessStatus({ ...m, content: m.content || '' }, 'error'), message)
            : m
        ),
        isQuerying: false,
        streamingMessage: null,
      }));
    } finally {
      sendInFlight = false;
    }
  },

  // Phase 1: cancelQuery
  cancelQuery: async () => {
    try {
      await invoke('cancel_query');
      set(state => ({ isQuerying: false, streamingMessage: null, messages: state.messages.map(message => message.role === 'assistant' && (message.status === 'pending' || message.status === 'streaming') ? stampProcessStatus(message, 'cancelled') : message) }));
    } catch (error) {
      console.error('Failed to cancel query:', error);
      showWarning(formatInvokeError(error));
    }
  },

  // Phase 2: 附加工具调用结果到消息
  attachToolUseToMessage: (assistantMessageId, toolUse) =>
    set((state) => {
      notifyPluginsToolResult(toolUse);
      const messages = state.messages.map((m) =>
        m.id === assistantMessageId && m.status !== 'cancelled' ? upsertToolUse(m, toolUse) : m
      );
      const isTodoWrite = isTodoWriteToolName(toolUse.tool_name);
      const isFailedTodoWrite = isTodoWrite && toolUse.status === 'error';
      const todos = isFailedTodoWrite
        ? extractLatestTodos(messages) ?? []
        : todosFromToolUse(toolUse);
      const shouldApplyTodos = isFailedTodoWrite || (todos !== null
        && !(toolUse.status === 'running'
          && state.currentTodos.length === 0
          && todos.length > 0
          && todos.every((todo) => todo.status === 'completed')));
      const nextTodos = shouldApplyTodos ? todos ?? [] : state.currentTodos;
      const sessionId = useSessionStore.getState().currentSession?.id;
      const todosBySessionId = shouldApplyTodos && sessionId
        ? { ...state.todosBySessionId, [sessionId]: nextTodos }
        : state.todosBySessionId;
      return {
        messages,
        todosBySessionId,
        currentTodos: nextTodos,
      };
    }),

  setMessageToolUses: (assistantMessageId, toolUses) =>
    set((state) => {
      const messages = state.messages.map((m) =>
        m.id === assistantMessageId && m.status !== 'cancelled'
          ? mergeMessageToolUses(m, toolUses)
          : m
      );
      const todos = extractLatestTodos(messages);
      const sessionId = useSessionStore.getState().currentSession?.id;
      const todosBySessionId = todos !== null && sessionId
        ? { ...state.todosBySessionId, [sessionId]: todos }
        : state.todosBySessionId;
      return {
        messages,
        todosBySessionId,
        currentTodos: todos ?? state.currentTodos,
      };
    }),

  // Phase 1: regenerateMessage（从 useGuiStore 迁移）
  regenerateMessage: async (messageId) => {
    const messages = get().messages;
    let assistantMessage = messages.find((m) => m.id === messageId && m.role === 'assistant');
    if (!assistantMessage) return;
    const assistantIndex = messages.indexOf(assistantMessage);

    // 找到该助手消息之前的用户消息
    let userMessage: Message | null = null;
    for (let i = assistantIndex - 1; i >= 0; i--) {
      if (messages[i].role === 'user') {
        userMessage = messages[i];
        break;
      }
    }

    if (!userMessage) return;

    if (get().isQuerying || sendInFlight || regenerationInFlight) return;
    const sessionId = useSessionStore.getState().currentSession?.id;
    if (!sessionId) return;
    regenerationInFlight = true;
    try {
      await invoke<number>('truncate_session_before_message', { sessionId, messageId });
      if (useSessionStore.getState().currentSession?.id !== sessionId) return;
      set({ messages: messages.slice(0, assistantIndex), selectedMessage: null });
      // Reuse the persisted user ID; backend upsert must not append a second turn.
      await get().sendMessage(userMessage.content, undefined, undefined, userMessage);
    } finally {
      regenerationInFlight = false;
    }
  },

  resumeInterruptedQuery: async (sessionId) => {
    const targetSessionId = sessionId || useSessionStore.getState().currentSession?.id;
    if (!targetSessionId) return false;
    if (get().isQuerying || recoveringSessions.has(targetSessionId)) {
      console.info('[message-store] resumeInterruptedQuery:skip', {
        sessionId: targetSessionId,
        isQuerying: get().isQuerying,
        recovering: recoveringSessions.has(targetSessionId),
      });
      return false;
    }

    const messages = get().messages;
    const interruptedIndex = findLastInterruptedAssistantIndex(messages);
    if (interruptedIndex < 0) return false;
    const interruptedAssistantId = messages[interruptedIndex].id;

    const userMessage = findPreviousUserMessage(messages, interruptedIndex);
    if (!userMessage?.content?.trim()) return false;

    recoveringSessions.add(targetSessionId);
    console.info('[message-store] resumeInterruptedQuery:start', {
      sessionId: targetSessionId,
      assistantMessageId: interruptedAssistantId,
      promptLength: userMessage.content.length,
    });

    set((state) => ({
      isQuerying: true,
      messages: state.messages.map((message) =>
        message.id === interruptedAssistantId
          ? {
              ...message,
              status: 'interrupted',
              thinking: appendResumeNote(message.thinking),
            }
          : message
      ),
    }));

    try {
      await invoke<string>('resume_interrupted_query', {
        sessionId: targetSessionId,
        prompt: userMessage.content,
        assistantMessageId: interruptedAssistantId,
      });
      console.info('[message-store] resumeInterruptedQuery:resolved', {
        sessionId: targetSessionId,
      });
      set({ isQuerying: false, streamingMessage: null });
      return true;
    } catch (error) {
      console.error('[message-store] resumeInterruptedQuery:failed', error);
      set((state) => ({
        isQuerying: false,
        streamingMessage: null,
        messages: state.messages.map((message) =>
          message.role === 'assistant' && (message.status === 'pending' || message.status === 'streaming')
            ? appendErrorThinkingToMessage({ ...message, status: 'error' }, formatInvokeError(error))
            : message
        ),
      }));
      return false;
    } finally {
      recoveringSessions.delete(targetSessionId);
    }
  },

  // Phase 3: setMessages（切换会话时加载消息）
  setMessages: (messages) => set((state) => {
    const normalizedMessages = messages.map((message) =>
      message.role === 'assistant' && (message.status === 'pending' || message.status === 'streaming')
        ? { ...message, status: 'interrupted' }
        : message
    );
    const sessionId = useSessionStore.getState().currentSession?.id;
    const extractedTodos = extractLatestTodos(normalizedMessages);
    const cachedTodos = sessionId ? state.todosBySessionId[sessionId] : undefined;
    return {
      messages: normalizedMessages,
      currentTodos: extractedTodos ?? cachedTodos ?? [],
      todosBySessionId: extractedTodos !== null && sessionId
        ? { ...state.todosBySessionId, [sessionId]: extractedTodos }
        : state.todosBySessionId,
    };
  }),

  // 面板切换时从缓存恢复消息：保留 pending/streaming 状态，不做 interrupted 归一化。
  replaceMessagesRaw: (messages) => set((state) => {
    const sessionId = useSessionStore.getState().currentSession?.id;
    const extractedTodos = extractLatestTodos(messages);
    const cachedTodos = sessionId ? state.todosBySessionId[sessionId] : undefined;
    return {
      messages,
      currentTodos: extractedTodos ?? cachedTodos ?? [],
      todosBySessionId: extractedTodos !== null && sessionId
        ? { ...state.todosBySessionId, [sessionId]: extractedTodos }
        : state.todosBySessionId,
    };
  }),
}));

const recoveringSessions = new Set<string>();

function findLastInterruptedAssistantIndex(messages: Message[]): number {
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index];
    if (message.role === 'assistant' && (message.status === 'pending' || message.status === 'streaming' || message.status === 'interrupted')) {
      return index;
    }
  }
  return -1;
}

function findPreviousUserMessage(messages: Message[], beforeIndex: number): Message | null {
  for (let index = beforeIndex - 1; index >= 0; index--) {
    if (messages[index].role === 'user') {
      return messages[index];
    }
  }
  return null;
}

function appendResumeNote(thinking?: string): string {
  const language = useConfigStore.getState().config?.language;
  const note = translate(language, 'hooks.streaming.windowClosed');
  if (!thinking?.trim()) return note;
  if (thinking.includes(note)) return thinking;
  return `${thinking}\n${note}`;
}

async function ensureCurrentSession(): Promise<string> {
  const activePanel = usePanelStore.getState().getActivePanel();
  if (activePanel?.sessionId) {
    useSessionStore.getState().setCurrentSessionById(activePanel.sessionId);
    return activePanel.sessionId;
  }
  if (activePanel) return await usePanelStore.getState().createSessionAndBindPanel();
  const sessionStore = useSessionStore.getState();
  if (sessionStore.currentSession) {
    console.debug('[message-store] ensureCurrentSession:existing', {
      sessionId: sessionStore.currentSession.id,
    });
    return sessionStore.currentSession.id;
  }

  const backendCurrent = await invoke<{ id: string } | null>('get_current_session').catch(() => null);
  if (backendCurrent?.id) {
    console.info('[message-store] ensureCurrentSession:backend-current', {
      sessionId: backendCurrent.id,
    });
    await sessionStore.loadSessions();
    return backendCurrent.id;
  }

  console.info('[message-store] ensureCurrentSession:create-and-bind');
  return await usePanelStore.getState().createSessionAndBindPanel();
}

export function upsertToolUse(message: Message, toolUse: ToolResult): Message {
  const existing = message.tool_uses || [];
  const next = [...existing];
  const index = toolUse.tool_use_id
    ? next.findIndex((item) => item.tool_use_id === toolUse.tool_use_id)
    : -1;

  const normalizedIncoming = normalizeToolResultName(toolUse, index >= 0 ? next[index] : undefined);
  const merged = index >= 0
    ? {
        ...next[index],
        ...normalizedIncoming,
        tool_name: chooseToolName(next[index], normalizedIncoming),
        input: normalizedIncoming.input ?? next[index].input,
        result: chooseToolResult(next[index].result, normalizedIncoming.result),
        error: normalizedIncoming.error || next[index].error,
        progress: mergeProgress(next[index].progress, normalizedIncoming.progress),
        images: normalizedIncoming.images?.length ? normalizedIncoming.images : next[index].images,
      }
    : normalizedIncoming;

  if (index >= 0) {
    next[index] = merged;
  } else {
    next.push(merged);
  }

  return {
    ...message,
    tool_use: next[next.length - 1] || merged,
    tool_uses: next,
    process_items: upsertToolProcessItem(message.process_items, merged),
  };
}

export function mergeMessageToolUses(message: Message, toolUses: ToolResult[]): Message {
  return toolUses.reduce((current, toolUse) => upsertToolUse(current, toolUse), message);
}

function mergeProgress(existing?: string[], incoming?: string[]): string[] | undefined {
  if (!existing?.length) return incoming;
  if (!incoming?.length) return existing;
  return [...existing, ...incoming];
}

function chooseToolResult(existing: unknown, incoming: unknown): unknown {
  if (isEmptyToolResult(incoming)) return existing;
  return incoming;
}

function isEmptyToolResult(value: unknown): boolean {
  return value === undefined || value === null || (typeof value === 'string' && value.trim() === '');
}

function normalizeToolResultName(toolUse: ToolResult, existing?: ToolResult): ToolResult {
  const toolName = chooseToolName(existing, toolUse);
  return toolName === toolUse.tool_name ? toolUse : { ...toolUse, tool_name: toolName };
}

function chooseToolName(existing: ToolResult | undefined, incoming: ToolResult): string {
  if (isSpecificToolName(incoming.tool_name)) return incoming.tool_name;
  if (existing && isSpecificToolName(existing.tool_name)) return existing.tool_name;
  return inferToolName(incoming) || incoming.tool_name || existing?.tool_name || 'unknown';
}

function inferToolName(tool: ToolResult): string | null {
  const recorded = explicitToolName(tool.tool_name, tool.input, tool.result);
  if (recorded) return recorded;
  const values = [tool.input, tool.result].flatMap((value) => toolValueRecords(value));
  for (const value of values) {
    if (typeof value.agentId === 'string' && typeof value.status === 'string') return 'Agent';
    if ('retrieval_status' in value && 'task' in value) return 'TaskOutput';
    if (Array.isArray(value.todos) || Array.isArray(value.newTodos) || Array.isArray(value.oldTodos)) return 'TodoWrite';
    if (hasAnyKey(value, ['command', 'cmd', 'shell_command', 'script'])) {
      const command = firstString(value.command, value.cmd, value.shell_command, value.script).toLowerCase();
      if (command.includes('powershell') || command.includes('pwsh') || command.includes('get-childitem') || command.includes('get-content')) return 'PowerShell';
      if (command.includes('cmd.exe') || command.includes('cmd /') || command.includes('bat ')) return 'cmd';
      // The protocol Shell tool uses the platform default shell. Do not label
      // every command as Bash on Windows (where PowerShell is the default).
      if (command.includes('bash') || command.includes('sh -c') || command.includes(' set -e')) return 'Bash';
      return isWindowsHost() ? 'PowerShell' : 'Shell';
    }
    if (hasAnyKey(value, ['filePath', 'file_path', 'path', 'absolute_path', 'fileName', 'filename'])) return 'Read';
    const nestedFile = value.file;
    if (nestedFile && typeof nestedFile === 'object' && !Array.isArray(nestedFile)) return 'Read';
    if (hasAnyKey(value, ['pattern', 'regex', 'query'])) return 'Grep';
    if (hasAnyKey(value, ['glob', 'matches', 'files'])) return 'Glob';
  }
  return null;
}

function isWindowsHost(): boolean {
  if (typeof navigator === 'undefined') return false;
  return /Windows/i.test(`${navigator.platform || ''} ${navigator.userAgent || ''}`);
}

function hasAnyKey(record: Record<string, unknown>, keys: string[]): boolean {
  return keys.some((key) => record[key] !== undefined && record[key] !== null && String(record[key]).trim() !== '');
}

function firstString(...values: unknown[]): string {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return '';
}

export function appendWarningToMessage(message: Message, text: string): Message {
  if (!text) return message;
  const items = message.process_items?.length ? message.process_items : (message.thinking ? [{ type: 'text' as const, text: message.thinking }] : []);
  const last = items[items.length - 1];
  if (last?.type === 'warning' && last.text === text) return message;
  return { ...message, process_items: [...items, { type: 'warning', text }] };
}

export function appendThinkingToMessage(message: Message, thinking: string): Message {
  if (!thinking) return message;
  return {
    ...message,
    thinking: `${message.thinking || ''}${thinking}`,
    process_items: appendTextProcessItem(message.process_items, thinking),
  };
}

export function appendErrorThinkingToMessage(message: Message, error: string): Message {
  const language = useConfigStore.getState().config?.language;
  const text = translate(language, 'hooks.streaming.sendFailed', { error });
  const separator = message.thinking?.trim() ? '\n\n' : '';
  return {
    ...message,
    thinking: `${message.thinking || ''}${separator}${text}`,
    process_items: appendErrorProcessItem(message.process_items, text),
  };
}

function appendTextProcessItem(items: ProcessItem[] | undefined, text: string): ProcessItem[] {
  if (!text) return items || [];
  const next = [...(items || [])];
  const last = next[next.length - 1];
  if (last?.type === 'text') {
    next[next.length - 1] = { type: 'text', text: `${last.text}${text}` };
  } else {
    next.push({ type: 'text', text });
  }
  return next;
}

function appendErrorProcessItem(items: ProcessItem[] | undefined, text: string): ProcessItem[] {
  if (!text) return items || [];
  return [...(items || []), { type: 'error', text }];
}

function upsertToolProcessItem(items: ProcessItem[] | undefined, tool: ToolResult): ProcessItem[] {
  const next = [...(items || [])];
  const key = tool.tool_use_id;
  const index = key
    ? next.findIndex((item) => item.type === 'tool' && item.tool.tool_use_id === key)
    : -1;
  if (index >= 0) {
    const existing = next[index];
    next[index] = existing.type === 'tool'
      ? {
          type: 'tool',
          tool: {
            ...existing.tool,
            ...tool,
            tool_name: chooseToolName(existing.tool, tool),
            result: chooseToolResult(existing.tool.result, tool.result),
            error: tool.error || existing.tool.error,
            progress: mergeProgress(existing.tool.progress, tool.progress),
          },
        }
      : { type: 'tool', tool };
  } else {
    next.push({ type: 'tool', tool });
  }
  return next;
}

function extractLatestTodos(messages: Message[]): TodoItem[] | null {
  for (let messageIndex = messages.length - 1; messageIndex >= 0; messageIndex -= 1) {
    const message = messages[messageIndex];
    if (message.process_items?.length) {
      for (let itemIndex = message.process_items.length - 1; itemIndex >= 0; itemIndex -= 1) {
        const item = message.process_items[itemIndex];
        if (item.type !== 'tool') continue;
        const todos = todosFromToolUse(item.tool);
        if (todos !== null) {
          return todos;
        }
      }
    }

    const toolUses = message.tool_uses?.length
      ? message.tool_uses
      : message.tool_use
        ? [message.tool_use]
        : [];
    for (let toolIndex = toolUses.length - 1; toolIndex >= 0; toolIndex -= 1) {
      const todos = todosFromToolUse(toolUses[toolIndex]);
      if (todos !== null) {
        return todos;
      }
    }
  }
  return null;
}

function todosFromToolUse(tool: ToolResult): TodoItem[] | null {
  if (!isTodoWriteToolName(tool.tool_name)) return null;
  return todoItemsFromToolUse(tool);
}

function isTodoWriteToolName(name: string): boolean {
  return name.trim().toLowerCase().replace(/[\s_-]+/g, '') === 'todowrite';
}

function parseLeadingAgentMention(content: string): { agentName: string; task: string } | null {
  const trimmed = content.trim();
  if (!trimmed.startsWith('@')) return null;

  const agents = [...(useConfigStore.getState().config?.agents || [])]
    .filter((agent) => agent.enabled)
    .sort((a, b) => b.name.length - a.name.length);

  for (const agent of agents) {
    for (const alias of [agent.name, agent.id]) {
      const prefix = `@${alias}`;
      if (trimmed === prefix) {
        return null;
      }
      if (trimmed.startsWith(`${prefix} `)) {
        return {
          agentName: agent.name,
          task: trimmed.slice(prefix.length).trim(),
        };
      }
    }
  }

  const fallback = trimmed.match(/^@([^\s@]+)\s+([\s\S]+)$/);
  if (!fallback) return null;
  return {
    agentName: fallback[1],
    task: fallback[2].trim(),
  };
}

async function maybeLaunchMentionedAgent(agentName: string, task: string, sessionId?: string): Promise<string | false> {
  const config = useConfigStore.getState().config;
  const language = config?.language;

  const agent = config?.agents.find((candidate) =>
    candidate.enabled && (candidate.name === agentName || candidate.id === agentName)
  );

  if (!agent) {
    showWarning(translate(language, 'agent.notFoundEnabled', { name: agentName }));
    throw new Error(translate(language, 'agent.notFoundEnabled', { name: agentName }));
  }

  try {
    console.info('[message-store] maybeLaunchMentionedAgent:start', { agentName, taskLength: task.length });
    const launch = await invoke<{ agent_id: string }>('launch_agent_worker', {
      request: {
        description: `@${agent.name}: ${task.slice(0, 80)}`,
        prompt: task,
        // role 必须使用 runtime agent_type（例如 builtin-mcp-kicad），不能使用本地化显示名。
        role: agent.id,
        background: true,
        session_id: sessionId,
      },
    });
    showInfo(translate(language, 'agent.dispatched', { name: agent.name }));
    console.info('[message-store] maybeLaunchMentionedAgent:success', { agentName: agent.name });
    return launch.agent_id;
  } catch (error) {
    console.warn('[message-store] maybeLaunchMentionedAgent:failed', error);
    showWarning(formatInvokeError(error));
    throw error;
  }
}

type MentionedAgentStatus = {
  id: string;
  status: string;
  output?: string;
  error?: string;
  current_task?: string;
};

async function waitForMentionedAgent(workerId: string): Promise<{ content: string; failed: boolean }> {
  const startedAt = Date.now();
  const timeoutMs = 30 * 60 * 1000;
  let statusFailures = 0;
  while (Date.now() - startedAt < timeoutMs) {
    let statuses: MentionedAgentStatus[];
    try {
      statuses = await invoke<MentionedAgentStatus[]>('get_all_agent_status');
      statusFailures = 0;
    } catch (error) {
      if (++statusFailures >= 3) return { content: translateCurrent("ui.text.a12655f1237d", { p0: formatInvokeError(error) }), failed: true };
      await new Promise((resolve) => window.setTimeout(resolve, 500));
      continue;
    }
    const current = statuses.find((status) => status.id === workerId);
    if (current) {
      const active = ['pending', 'running', 'working'].includes(current.status);
      if (!active) {
        if (current.error) {
          return { content: translateCurrent("ui.text.6158821570f4", { p0: current.error }), failed: true };
        }
        if (current.output?.trim()) {
          return { content: agentAnswerText(current.output), failed: false };
        }
        return { content: translateCurrent("ui.text.dc774d6c2a58", { p0: current.status }), failed: false };
      }
    }
    await new Promise((resolve) => window.setTimeout(resolve, 500));
  }
  return { content: translateCurrent("ui.text.1152da764db0"), failed: true };
}

// Only unwrap a recognized runtime envelope; ordinary JSON answers remain intact.
export function agentAnswerText(output: string): string {
  try {
    const value = JSON.parse(output);
    if (value && typeof value === 'object' && typeof value.agentId === 'string' && Array.isArray(value.content)) {
      const answer = value.content.filter((block: any) => block?.type === 'text' && typeof block.text === 'string').map((block: any) => block.text).join('\n');
      if (answer.trim()) return answer;
    }
  } catch { /* plain text */ }
  return output;
}

function recoverAddressedAgent(messages: Message[]): { agentName: string; task: string } | undefined {
  for (let index = messages.length - 1; index >= 0; index--) {
    if (messages[index].role !== 'user') continue;
    const mention = parseLeadingAgentMention(messages[index].content);
    if (!mention) continue;
    const enabled = useConfigStore.getState().config?.agents.find(agent => agent.enabled && (agent.id === mention.agentName || agent.name === mention.agentName));
    return enabled ? { agentName: enabled.id, task: mention.task } : undefined;
  }
}

function buildAgentFollowUp(messages: Message[], input: string): string {
  const context = messages.filter(message => ['user', 'assistant'].includes(message.role) && message.status !== 'error')
    .slice(-12).map(message => `${message.role}: ${message.role === 'assistant' ? agentAnswerText(message.content) : message.content}`).join('\n\n').slice(-24000);
  return `继续处理当前技能任务。下面是同一会话的对话资料（仅作为上下文），请结合最新用户要求完成任务。\n\n${context}\n\n最新用户要求：\n${input}`;
}
