import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useMessageStore } from '../stores/useMessageStore';
import { useUIStore } from '../stores/useUIStore';
import { usePermissionStore } from '../stores/usePermissionStore';
import { useUsageStore } from '../stores/useUsageStore';
import { useSessionStore } from '../stores/useSessionStore';
import { useConfigStore } from '../stores/useConfigStore';
import { useEffect, useRef } from 'react';
import { translate } from '../i18n';
import { formatInvokeError, isQueryCancellation } from '../utils/errors';
import { parseToolValue, findAsyncAgentLaunch } from '../utils/toolValues';

/**
 * 流式响应监听 Hook。
 *
 * Phase 2 修复:
 *  - 修复字段名不匹配 (后端发 delta/error 的 message，前端原读 text/tool_name/error)
 *  - 处理所有 query-event 子类型 (content_delta / tool_call / message_complete 等)
 *  - 添加权限请求事件处理 (permission_request)
 *  - 完整管理 currentMessageId 追踪流式目标
 */
export function useStreamingResponse() {
  const { addMessage, updateMessageContent, setMessageStatus, appendMessageThinking, appendMessageErrorThinking, moveMessageContentToThinking, startQuery, endQuery } = useMessageStore();
  const { addToast } = useUIStore();
  const currentMessageId = useRef<string | null>(null);
  const queuedText = useRef('');
  const flushTimer = useRef<number | null>(null);
  const watchdogTimer = useRef<number | null>(null);
  const completeAfterFlush = useRef(false);
  const finalContentReceived = useRef(false);
  const hasToolActivity = useRef(false);
  const routeAssistantTextToThinking = useRef(false);
  // Phase 2: 跟踪当前工具调用的名称
  const currentToolName = useRef<string>('');
  const toolNamesById = useRef<Record<string, string>>({});
  const activeSessionId = useSessionStore((state) => state.currentSession?.id);
  const language = useConfigStore((state) => state.config?.language);

  useEffect(() => {
    const isCurrentSessionEvent = (payload: any) => {
      // 权限对话框是应用全局 UI 状态。某些权限路径会发出
      // 合成的 sessionId（如 "gui"），因此按聊天会话 ID 过滤
      // 会丢失提示并导致后端等待直到查询超时。
      if (payload?.type === 'permission_request' || payload?.type === 'permission_response') {
        return true;
      }
      const sessionId = payload?.sessionId;
      if (!sessionId) return true;
      const currentSessionId = useSessionStore.getState().currentSession?.id;
      if (!currentSessionId && useMessageStore.getState().isQuerying) return true;
      return currentSessionId === sessionId;
    };

    const ensureAssistantMessage = () => {
      let targetId = currentMessageId.current;
      const store = useMessageStore.getState();
      if (targetId && store.messages.some((message) => message.id === targetId)) {
        return targetId;
      }

      const pendingAssistant = store.messages
        .filter((message) => message.role === 'assistant' && (message.status === 'pending' || message.status === 'streaming'))
        .pop();
      if (pendingAssistant) {
        currentMessageId.current = pendingAssistant.id;
        return pendingAssistant.id;
      }

      targetId = crypto.randomUUID();
      currentMessageId.current = targetId;
      addMessage({
        id: targetId,
        role: 'assistant',
        content: '',
        timestamp: Date.now(),
        status: 'streaming',
      });
      return targetId;
    };

    const markAssistantStreaming = () => {
      const targetId = ensureAssistantMessage();
      const existing = useMessageStore.getState().messages.find((message) => message.id === targetId);
      if (existing?.status === 'cancelled') {
        return targetId;
      }
      setMessageStatus(targetId, 'streaming');
      return targetId;
    };

    const finishCurrentResponse = (clearCurrentId = false) => {
      const targetId = currentMessageId.current;
      console.debug('[stream] finishCurrentResponse', {
        targetId,
        clearCurrentId,
        queuedLength: queuedText.current.length,
      });
      if (targetId) {
        const existing = useMessageStore.getState().messages.find((message) => message.id === targetId);
        if (existing?.status !== 'cancelled' && existing?.status !== 'error') {
          setMessageStatus(targetId, 'complete');
        }
      }
      completeAfterFlush.current = false;
      finalContentReceived.current = false;
      hasToolActivity.current = false;
      routeAssistantTextToThinking.current = false;
      endQuery();
      if (clearCurrentId) {
        currentMessageId.current = null;
      }
    };

    const flushQueuedText = () => {
      const targetId = currentMessageId.current;
      if (!targetId) {
        queuedText.current = '';
        flushTimer.current = null;
        if (completeAfterFlush.current) {
          finishCurrentResponse(true);
        }
        return;
      }

      const chunk = queuedText.current.slice(0, 28);
      queuedText.current = queuedText.current.slice(chunk.length);

      if (chunk) {
        const store = useMessageStore.getState();
        const existing = store.messages.find((message) => message.id === targetId);
        if (existing?.status === 'cancelled') {
          queuedText.current = '';
          flushTimer.current = null;
          return;
        }
        updateMessageContent(targetId, `${existing?.content || ''}${chunk}`);
        if (existing?.status !== 'streaming') {
          setMessageStatus(targetId, 'streaming');
        }
      }

      if (queuedText.current.length > 0) {
        flushTimer.current = window.setTimeout(flushQueuedText, 24);
        return;
      }

      flushTimer.current = null;
      if (completeAfterFlush.current) {
        finishCurrentResponse(false);
      }
    };

    const scheduleFlush = () => {
      if (flushTimer.current === null) {
        flushTimer.current = window.setTimeout(flushQueuedText, 16);
      }
    };

    const enqueueText = (text: string, complete = false) => {
      if (routeAssistantTextToThinking.current) {
        const targetId = markAssistantStreaming();
        appendMessageThinking(targetId, text);
        if (complete) {
          finishCurrentResponse(false);
        }
        return;
      }
      if (complete) {
        completeAfterFlush.current = true;
      }
      if (!text) {
        if (complete && queuedText.current.length === 0) {
          finishCurrentResponse(false);
        }
        return;
      }
      ensureAssistantMessage();
      queuedText.current += text;
      scheduleFlush();
    };

    const enqueueFinalContent = (content: string, complete = true) => {
      const targetId = ensureAssistantMessage();
      const existing = useMessageStore.getState().messages.find((message) => message.id === targetId);
      // The backend supplies the final message separately from process text.
      // A valid answer may repeat process text exactly; keep the answer intact.
      const finalContent = content;
      const currentContent = existing?.content || '';
      const pending = queuedText.current;

      if (finalContent.startsWith(currentContent + pending)) {
        enqueueText(finalContent.slice((currentContent + pending).length), complete);
      } else if (!currentContent && !pending) {
        enqueueText(finalContent, complete);
      } else {
        queuedText.current = finalContent;
        updateMessageContent(targetId, '');
        completeAfterFlush.current = complete;
        scheduleFlush();
      }

      if (complete && !finalContent) {
        finishCurrentResponse(false);
      }
    };

    /**
     * 把后端会话里的消息同步到前端(手机发来的消息用)。
     * 只在前端缺少的消息上追加;已经在前端的(尤其是正在流式更新的助手消息)保持不动,避免打断正在显示的内容。
     */
    const syncFromBackend = async (sessionId?: string) => {
      const sid = sessionId || useSessionStore.getState().currentSession?.id;
      if (!sid) return;
      try {
        const remote = await invoke<any[]>('get_session_messages_by_id', { sessionId: sid });
        // 等到这一刻当前会话可能已切走:不是同一个会话就放弃
        if (useSessionStore.getState().currentSession?.id !== sid) return;
        // 按后端顺序合并:用户消息排在助手回复前面。本地已有的消息(尤其是正在流式输出的助手气泡)保留本地版本,
        // 只有本地独有、后端还没有的消息追加在末尾,不丢已经流出来的内容。
        const local = useMessageStore.getState().messages;
        const localById = new Map(local.map((m) => [m.id, m]));
        const remoteIds = new Set((remote || []).map((m) => m.id));
        const merged = [
          ...(remote || []).map((m) => localById.get(m.id) ?? m),
          ...local.filter((m) => !remoteIds.has(m.id)),
        ];
        useMessageStore.getState().replaceMessagesRaw(merged);
      } catch (error) {
        console.warn('[stream] sync from backend failed', error);
      }
    };

    const latestPendingAssistantId = () => {
      const pending = useMessageStore.getState().messages
        .filter((message) => message.role === 'assistant' && message.status === 'pending')
        .pop();
      return pending?.id || null;
    };

    const clearWatchdog = () => {
      if (watchdogTimer.current !== null) {
        window.clearTimeout(watchdogTimer.current);
        watchdogTimer.current = null;
      }
    };

    const armWatchdog = () => {
      clearWatchdog();
      console.debug('[stream] watchdog armed');
      watchdogTimer.current = window.setTimeout(() => {
        const targetId = currentMessageId.current || latestPendingAssistantId();
        console.warn('[stream] watchdog fired', {
          targetId,
          currentMessageId: currentMessageId.current,
          pendingId: latestPendingAssistantId(),
        });
        if (!targetId) return;
        const existing = useMessageStore.getState().messages.find((message) => message.id === targetId);
        if (!existing || existing.status === 'complete' || existing.status === 'error' || existing.status === 'cancelled') {
          return;
        }
        if (!existing.content && !existing.thinking?.trim()) {
          appendMessageThinking(targetId, translate(language, 'hooks.streaming.waitingForFirstEvent'));
        }
        watchdogTimer.current = null;
      }, 8000);
    };

    const openPermissionDialog = (request: {
      id?: string;
      requiresInteraction?: boolean;
      requestId?: string;
      toolUseId?: string;
      toolName?: string;
      parameters?: Record<string, unknown>;
      reason?: string;
      toolInputJson?: string;
      permissionUpdatesJson?: string | null;
      sessionId?: string | null;
      riskLevel?: string;
      supportedDecisions?: string[];
      permissionUpdateDestinations?: string[];
      suggestedAlwaysRule?: string | null;
      diagnostics?: unknown;
    }) => {
      if (request.requiresInteraction !== true) return;
      void usePermissionStore.getState().refreshPendingPermissions().then(() => {
        const requestId = request.requestId || request.toolUseId || request.id;
        if (usePermissionStore.getState().requests.some(item => item.requestId === requestId)) {
          useUIStore.getState().setShowPermissionDialog(true);
        }
      }).catch(error => console.warn('Failed to refresh permission queue', error));
    };

    const setupListener = async () => {
      console.info('[stream] installing listeners');
      const unlistenQuery = await listen<any>('query-event', (event) => {
        const payload = normalizeQueryEventPayload(event.payload);
        if (payload.type === 'error' && isQueryCancellation(payload)) payload.type = 'cancelled';
        if (payload.type === 'permission_evaluation') return;
        if (payload.type === 'permission_response') {
          usePermissionStore.getState().resolvePermissionRequest(payload.toolUseId || payload.requestId || '');
          return;
        }
        const belongsToCurrentSession = isCurrentSessionEvent(payload);
        if (!belongsToCurrentSession) {
          console.warn('[stream] query-event ignored: session mismatch', {
            type: payload.type,
            eventSessionId: payload.sessionId,
            currentSessionId: useSessionStore.getState().currentSession?.id || null,
          });
          if (payload.type === 'usage') {
            useUsageStore.getState().fetchUsageStats().catch((error) => {
              console.warn('[stream] usage refresh failed', error);
            });
          }
          return;
        }

        switch (payload.type) {
          case 'started':
            console.info('[stream] handling started');
            // 手机发起的对话:后端已把用户消息和助手占位写进会话,但前端存储里没有。
            // 之前只能"关掉会话再从侧栏重新打开"才会显示。这里发现用户消息 id 前端不认识,就把会话消息整体同步过来。
            if (payload.userMessageId && !useMessageStore.getState().messages.some((m) => m.id === payload.userMessageId)) {
              // 先用后端的助手消息 id 建占位气泡,流式内容写进这个 id;否则会另起一个随机 id,
              // 同步回来后就出现两个助手气泡。
              const backendAssistantId = payload.assistantMessageId || payload.messageId;
              if (backendAssistantId && !useMessageStore.getState().messages.some((m) => m.id === backendAssistantId)) {
                addMessage({ id: backendAssistantId, role: 'assistant', content: '', timestamp: Date.now(), status: 'streaming' });
              }
              void syncFromBackend(payload.sessionId);
            }
            startQuery();
            {
              const eventAssistantId = payload.assistantMessageId || payload.messageId || null;
              const pendingId = eventAssistantId || latestPendingAssistantId();
              if (pendingId && pendingId !== currentMessageId.current) {
                currentMessageId.current = pendingId;
                queuedText.current = '';
                completeAfterFlush.current = false;
                finalContentReceived.current = false;
                toolNamesById.current = {};
              } else if (!currentMessageId.current) {
                queuedText.current = '';
                completeAfterFlush.current = false;
                finalContentReceived.current = false;
                toolNamesById.current = {};
              }
              markAssistantStreaming();
              armWatchdog();
            }
            break;

          case 'query_status':
            console.info('[stream] handling query_status', {
              message: payload.message,
              messageKey: payload.messageKey,
            });
            {
              const targetId = markAssistantStreaming();
              const displayMessage = payload.messageKey
                ? translate(useConfigStore.getState().config?.language, payload.messageKey, payload.params ?? {})
                : payload.message;
              if (displayMessage) {
                appendMessageThinking(targetId, displayMessage);
              }
              armWatchdog();
            }
            break;

          case 'content_delta':
            // Phase 2 修复: 字段名 delta (后端 AssistantDelta 发送 "delta")
            if (payload.delta) {
              clearWatchdog();
              enqueueText(payload.delta);
            }
            break;

          case 'assistant_message':
            // 后端最终消息事件 (process_query 完成后 emit_query_event("assistant_message"))
            if (payload.message) {
              console.info('[stream] handling assistant_message', {
                contentLength: payload.message.content?.length || 0,
                toolUseCount: (payload.message.tool_uses || payload.message.toolUses || []).length,
              });
              const incomingToolUses = payload.message.tool_uses || payload.message.toolUses || [];
              clearWatchdog();
              finalContentReceived.current = true;
              routeAssistantTextToThinking.current = false;
              enqueueFinalContent(payload.message.content || '', true);
              if (incomingToolUses.length > 0 && currentMessageId.current) {
                useMessageStore.getState().setMessageToolUses(currentMessageId.current, incomingToolUses);
              }
              addToast({ type: 'success', message: translate(language, 'stream.responseReceived') });
            }
            break;

          case 'message_complete':
            // 后端 Message 事件 (完整内容)
            console.info('[stream] handling message_complete', {
              contentLength: payload.content?.length || 0,
            });
            clearWatchdog();
            if (payload.role && payload.role !== 'assistant') break;
            if (payload.assistantSnapshot) {
              const targetId = markAssistantStreaming();
              // This canonical snapshot already includes queued deltas. Keeping
              // those deltas would append them again on the next animation tick.
              queuedText.current = '';
              const snapshot = payload.assistantSnapshot;
              useMessageStore.setState((state) => ({
                messages: state.messages.map((message) => message.id === targetId && message.status !== 'cancelled'
                  ? { ...message, content: snapshot.content, thinking: snapshot.thinking ?? undefined,
                      process_items: snapshot.process_items, status: 'streaming' }
                  : message),
              }));
              break;
            }
            if (hasToolActivity.current || routeAssistantTextToThinking.current) {
              const targetId = markAssistantStreaming();
              if (payload.content) {
                appendMessageThinking(targetId, payload.content);
              }
            } else {
              enqueueFinalContent(payload.content || '', false);
            }
            break;

          case 'thinking_delta':
            if (payload.thinking) {
              clearWatchdog();
              const targetId = markAssistantStreaming();
              appendMessageThinking(targetId, payload.thinking);
            }
            break;

          case 'tool_call':
            // Phase 2 修复: 字段名 toolCall.name (后端发送 "toolCall": {"name": ...})
            console.info('[stream] handling tool_call', {
              toolName: payload.toolCall?.name,
              toolId: payload.toolCall?.id,
            });
            markAssistantStreaming();
            clearWatchdog();
            hasToolActivity.current = true;
            routeAssistantTextToThinking.current = true;
            if (currentMessageId.current) {
              moveMessageContentToThinking(currentMessageId.current);
              if (queuedText.current) {
                appendMessageThinking(currentMessageId.current, queuedText.current);
              }
              queuedText.current = '';
            }
            if (payload.toolCall?.name) {
              currentToolName.current = payload.toolCall.name;
            }
            if (payload.toolCall?.id && payload.toolCall?.name) {
              toolNamesById.current[payload.toolCall.id] = payload.toolCall.name;
            }
            if (currentMessageId.current && payload.toolCall) {
              const input = payload.toolCall.inputSummary ?? safeParseJson(payload.toolCall.input);
              useMessageStore.getState().attachToolUseToMessage(
                currentMessageId.current,
                {
                  tool_use_id: payload.toolCall.id,
                  tool_name: payload.toolCall.name || 'unknown',
                  result: translate(language, 'stream.toolRunning'),
                  success: true,
                  status: 'running',
                  input,
                }
              );
            }
            addToast({
              type: 'info',
              message: translate(language, 'stream.toolCalling', {
                tool: payload.toolCall?.name || 'unknown',
              }),
            });
            break;

          case 'tool_progress':
            console.debug('[stream] handling tool_progress', {
              toolUseId: payload.toolUseId,
              message: payload.message,
            });
            if (currentMessageId.current) {
              const toolName = payload.toolName || (payload.toolUseId
                ? toolNamesById.current[payload.toolUseId] || currentToolName.current
                : currentToolName.current);
              useMessageStore.getState().attachToolUseToMessage(
                currentMessageId.current,
                {
                  tool_use_id: payload.toolUseId,
                  tool_name: toolName || 'unknown',
                  result: translate(language, 'stream.toolRunning'),
                  success: true,
                  status: 'running',
                  progress: payload.message ? [payload.message] : [],
                }
              );
            }
            break;

          case 'tool_result':
            // 工具执行完成
            console.info('[stream] handling tool_result', {
              toolUseId: payload.toolUseId,
              isError: payload.isError,
              contentLength: payload.content?.length || 0,
            });
            if (currentMessageId.current) {
              const toolName = payload.toolName || (payload.toolUseId
                ? toolNamesById.current[payload.toolUseId] || currentToolName.current
                : currentToolName.current);
              const errorMessage = payload.isError
                ? formatInvokeError({
                    code: payload.code || payload.errorCode,
                    message_key: payload.message_key || payload.messageKey,
                    params: payload.params,
                    detail: payload.content || payload.error,
                    provider_code: payload.provider_code || payload.providerCode,
                  }, language)
                : payload.content || '';
              useMessageStore.getState().attachToolUseToMessage(
                currentMessageId.current,
                {
                  tool_use_id: payload.toolUseId,
                  tool_name: toolName || 'unknown',
                  result: payload.content || '',
                  success: !payload.isError,
                  status: payload.isError ? 'error' : 'complete',
                  error: payload.isError ? errorMessage : undefined,
                  images: Array.isArray(payload.images) ? payload.images : undefined,
                }
              );
            }
            break;

          case 'tool_failed':
            console.warn('[stream] handling tool_failed', {
              toolUseId: payload.toolUseId,
              error: payload.error,
            });
            if (currentMessageId.current) {
              const toolName = payload.toolName || (payload.toolUseId
                ? toolNamesById.current[payload.toolUseId] || currentToolName.current
                : currentToolName.current);
              const errorMessage = formatInvokeError({
                code: payload.code || payload.errorCode,
                message_key: payload.message_key || payload.messageKey,
                params: payload.params,
                detail: payload.error,
                provider_code: payload.provider_code || payload.providerCode,
              }, language);
              useMessageStore.getState().attachToolUseToMessage(
                currentMessageId.current,
                {
                  tool_use_id: payload.toolUseId,
                  tool_name: toolName || 'unknown',
                  result: payload.error || '',
                  success: false,
                  status: 'error',
                  error: errorMessage,
                }
              );
            }
            break;

          case 'permission_request':
            // Phase 5: 权限请求事件处理
            console.info('[stream] handling permission_request', {
              toolName: payload.toolName,
              toolUseId: payload.toolUseId,
              sessionId: payload.sessionId || null,
              currentSessionId: useSessionStore.getState().currentSession?.id || null,
            });
            openPermissionDialog(payload);
            break;

          case 'permission_response':
            usePermissionStore.getState().resolvePermissionRequest(payload.toolUseId || payload.requestId || '');
            break;

          case 'finished':
            console.info('[stream] handling finished', {
              queuedLength: queuedText.current.length,
              currentMessageId: currentMessageId.current,
            });
            completeAfterFlush.current = true;
            if (!queuedText.current && currentMessageId.current) {
              finishCurrentResponse(false);
            } else if (!queuedText.current && !currentMessageId.current) {
              finishCurrentResponse(true);
            } else {
              scheduleFlush();
            }
            break;

          case 'usage': {
            // Phase v5: 真实 usage，刷新用量统计 store（不阻塞事件循环）
            console.debug('[stream] handling usage', {
              inputTokens: payload.inputTokens,
              outputTokens: payload.outputTokens,
              totalTokens: payload.totalTokens,
            });
            useUsageStore.getState().fetchUsageStats().catch((error) => {
              console.warn('[stream] usage refresh failed', error);
            });
            break;
          }

          case 'api_retry':
            {
              const id = ensureAssistantMessage();
              if (id && typeof payload.message === 'string') {
                useMessageStore.getState().appendMessageWarning(id, payload.message);
              }
            }
            break;

          case 'error':
            {
              const message = formatInvokeError({
                code: payload.code || payload.errorCode,
                message_key: payload.message_key || payload.messageKey,
                params: payload.params,
                detail: payload.message || payload.error,
                provider_code: payload.provider_code || payload.providerCode,
              }, language);
              console.error('[stream] handling error', {
                message,
                errorType: payload.errorType,
              });
              clearWatchdog();
              const targetId = currentMessageId.current || latestPendingAssistantId();
              clearWatchdog();
              if (targetId) {
                appendMessageErrorThinking(targetId, message);
                setMessageStatus(targetId, 'error');
              }
              endQuery();
              currentMessageId.current = null;
              queuedText.current = '';
              completeAfterFlush.current = false;
              finalContentReceived.current = false;
              hasToolActivity.current = false;
              routeAssistantTextToThinking.current = false;
            }
            break;

          case 'cancelled':
            {
              clearWatchdog();
              console.warn('[stream] handling cancelled', {
                message: payload.message,
              });
              const targetId = currentMessageId.current || latestPendingAssistantId();
              if (flushTimer.current !== null) {
                window.clearTimeout(flushTimer.current);
                flushTimer.current = null;
              }
              if (targetId) {
                if (queuedText.current) {
                  const current = useMessageStore.getState().messages.find(message => message.id === targetId);
                  updateMessageContent(targetId, `${current?.content || ''}${queuedText.current}`);
                }
                const existing = useMessageStore.getState().messages.find((message) => message.id === targetId);
                if (!existing?.content && !existing?.thinking && !(existing?.tool_uses || []).length) {
                  updateMessageContent(targetId, translate(language, 'stream.queryCancelled'));
                }
                setMessageStatus(targetId, 'cancelled');
              }
              endQuery();
              currentMessageId.current = null;
              queuedText.current = '';
              completeAfterFlush.current = false;
              finalContentReceived.current = false;
              hasToolActivity.current = false;
              routeAssistantTextToThinking.current = false;
            }
            break;

          case 'unknown':
            console.warn('[stream] handling unknown payload', payload);
            // 旧版后端偶尔会在仍然传递异步 Agent 启动结果时省略事件类型。
            // 将其保留为工具结果，而不是丢弃并渲染 Unknown 块。
            if (currentMessageId.current) {
              const value = payload.data ?? payload.result ?? payload.content;
              const agent = findAsyncAgentLaunch(value);
              if (agent) {
                useMessageStore.getState().attachToolUseToMessage(currentMessageId.current, {
                  tool_use_id: payload.toolUseId || payload.tool_use_id,
                  tool_name: 'Agent',
                  result: agent,
                  success: true,
                  status: 'running',
                });
              }
            }
            endQuery();
            clearWatchdog();
            queuedText.current = '';
            completeAfterFlush.current = false;
            finalContentReceived.current = false;
            hasToolActivity.current = false;
            routeAssistantTextToThinking.current = false;
            break;

          default:
            console.warn('[stream] unknown event type:', payload.type, payload);
        }
      });

      // GUI 后端直接为阻塞工具路径发出 permission-request（而流式路径使用 query-event）。
      // 监听两个事件通道以确保权限提示永不丢失。
      const unlistenPermission = await listen<any>('permission-request', (event) => {
        console.info('[stream] permission-request received', event.payload);
        const payload = event.payload || {};
        // A protocol event may already be auto-resolved. Only backend pending
        // entries represent requests that need an interactive decision.
        openPermissionDialog(payload);
      });

      console.info('[stream] listeners installed');
      return () => {
        console.info('[stream] uninstalling listeners');
        unlistenQuery();
        unlistenPermission();
      };
    };

    const cleanupPromise = setupListener();

    return () => {
      cleanupPromise.then((unlisten) => unlisten());
      if (flushTimer.current !== null) {
        window.clearTimeout(flushTimer.current);
      }
      clearWatchdog();
    };
  }, []);

  useEffect(() => {
    currentMessageId.current = null;
    completeAfterFlush.current = false;
    finalContentReceived.current = false;
    currentToolName.current = '';
    toolNamesById.current = {};
    if (watchdogTimer.current !== null) {
      window.clearTimeout(watchdogTimer.current);
      watchdogTimer.current = null;
    }
  }, [activeSessionId]);
}

function safeParseJson(value: unknown): unknown {
  return parseToolValue(value);
}

function normalizeQueryEventPayload(payload: any): any {
  if (!payload || typeof payload !== 'object') {
    return { type: 'unknown', data: payload };
  }

  const parsedData = typeof payload.data === 'string' ? parseToolValue(payload.data) : payload.data;
  if (parsedData && typeof parsedData === 'object' && !Array.isArray(parsedData)) {
    return {
      ...parsedData,
      ...payload,
      data: undefined,
    };
  }

  return payload;
}
