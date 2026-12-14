import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore } from './useConfigStore';

export interface PermissionRequest {
  id: string;
  toolName: string;
  parameters: Record<string, unknown>;
  reason: string;
  requestId: string;
  workerName?: string | null;
  permissionUpdatesJson?: string | null;
  sessionId?: string | null;
  riskLevel?: 'low' | 'medium' | 'high' | string;
  supportedDecisions?: PermissionDecision[];
  permissionUpdateDestinations?: string[];
  suggestedAlwaysRule?: string | null;
  diagnostics?: PermissionDiagnostics;
}

export interface PermissionDiagnostics {
  updateDiff: PermissionUpdateDiagnostic[];
  existingRules: PermissionRuleDiagnostic[];
  shadowedRules: PermissionShadowDiagnostic[];
  managedRulesOnly: boolean;
}

export interface PermissionUpdateDiagnostic {
  operation: string;
  behavior?: string | null;
  destination: string;
  rules: string[];
  directories: string[];
  mode?: string | null;
  persistent: boolean;
  effective: boolean;
}

export interface PermissionRuleDiagnostic {
  rule: string;
  behavior: string;
  source: string;
  sourcePath?: string | null;
  matchesRequest: boolean;
  active: boolean;
}

export interface PermissionShadowDiagnostic {
  rule: string;
  reason: string;
  shadowedBy: string;
  shadowedBySource: string;
  fix: string;
}

export type PermissionDecision = 'allow' | 'allow_session' | 'allow_poem_session' | 'allow_global_poem_session' | 'apply_suggestions' | 'always_allow' | 'deny';
export interface PermissionSubmission {
  decision: PermissionDecision;
  feedback?: string;
  editedRule?: string;
}

interface PermissionState {
  requests: PermissionRequest[];
  activeRequest: PermissionRequest | null;
  handlePermissionRequest: (request: PermissionRequest) => void;
  resolvePermissionRequest: (requestId: string) => void;
  refreshPendingPermissions: () => Promise<void>;
  activateForSession: (sessionId?: string | null) => void;
  submitPermissionResponse: (requestId: string, submission: PermissionSubmission) => Promise<number>;
  clearActiveRequest: () => void;
}

// Late events and in-flight snapshots must not reopen a request already decided.
const resolvedPermissionIds = new Set<string>();
let permissionQueueRevision = 0;
let latestPermissionRefresh = 0;

export const usePermissionStore = create<PermissionState>((set, get) => ({
  requests: [],
  activeRequest: null,

  resolvePermissionRequest: (requestId) => {
    if (!requestId) return;
    resolvedPermissionIds.add(requestId);
    while (resolvedPermissionIds.size > 4096) resolvedPermissionIds.delete(resolvedPermissionIds.values().next().value!);
    permissionQueueRevision++;
    set(state => {
      const requests = state.requests.filter(request => request.requestId !== requestId);
      return { requests, activeRequest: requests.find(request => request.requestId === state.activeRequest?.requestId) || requests[0] || null };
    });
  },

  handlePermissionRequest: (request) => set((state) => {
    if (resolvedPermissionIds.has(request.requestId)) return state;
    permissionQueueRevision++;
    const nextRequests = state.requests.some((existing) => existing.requestId === request.requestId)
      ? state.requests.map((existing) => existing.requestId === request.requestId ? request : existing)
      : [...state.requests, request];
    console.info('[permission-store] request queued', {
      requestId: request.requestId,
      toolName: request.toolName,
      activeRequestId: state.activeRequest?.requestId || request.requestId,
      queueLength: nextRequests.length,
    });
    return {
      // 当新事件到达时始终恢复活动请求。这在后端刷新在权限事件
      // 传输过程中短暂替换队列后很重要。
      // 也处理 activeRequest 刚被清除但新请求到达的情况。
      activeRequest: nextRequests.find(item => item.requestId === state.activeRequest?.requestId) || nextRequests[0] || request,
      requests: nextRequests,
    };
  }),

  refreshPendingPermissions: async () => {
    const revision = permissionQueueRevision;
    const refresh = ++latestPermissionRefresh;
    const pending = await invoke<PermissionRequest[]>('list_pending_permissions');
    if (refresh !== latestPermissionRefresh) return;
    set((state) => {
      // 后端队列由 GUI 和 TUI 共享，是数据的唯一来源。
      // 替换快照会移除由另一个前端解决的请求；
      // 合并会导致过时的提示无限期可见。
      const snapshot = (Array.isArray(pending) ? pending : []).filter(request => !resolvedPermissionIds.has(request.requestId));
      const requests = revision === permissionQueueRevision ? snapshot : [
        ...state.requests,
        ...snapshot.filter(request => !state.requests.some(current => current.requestId === request.requestId)),
      ];
      return {
        requests,
        activeRequest: requests.find(request => request.requestId === state.activeRequest?.requestId) || requests[0] || null,
      };
    });
  },

  activateForSession: (sessionId) => set((state) => {
    // 优先选择当前会话，但当待处理工作属于另一个会话时保留确定性恢复条目。
    // 状态栏随后可以重新打开队列，而不是显示非零计数但没有模态内容。
    const nextActive = state.requests.find((request) => !request.sessionId || request.sessionId === sessionId)
      || state.requests[0]
      || null;
    return { activeRequest: nextActive };
  }),

  submitPermissionResponse: async (requestId, submission) => {
    const { decision, feedback, editedRule } = submission;
    const resolvedRequestIds = await invoke<string[]>('submit_permission', { requestId, decision, feedback, editedRule });
    if (decision === 'always_allow') {
      useConfigStore.getState().loadConfig()
        .catch((error) => console.warn('[permission-store] refresh config after always_allow failed', error));
      // 弹窗里的“始终允许”变成了当前会话的会话级覆盖：让聊天框的档位选择器跟上。
      window.dispatchEvent(new Event('permission-presets-updated'));
    }
    const resolvedSet = new Set(resolvedRequestIds?.length ? resolvedRequestIds : [requestId]);
    permissionQueueRevision++;
    for (const id of resolvedSet) resolvedPermissionIds.add(id);
    while (resolvedPermissionIds.size > 512) resolvedPermissionIds.delete(resolvedPermissionIds.values().next().value!);
    let remaining = 0;
    set((state) => ({
      ...(() => {
        const nextRequests = state.requests.filter((request) => !resolvedSet.has(request.requestId));
        remaining = nextRequests.length;
        const nextActive = state.activeRequest && resolvedSet.has(state.activeRequest.requestId)
          ? nextRequests[0] || null
          : state.activeRequest;
        console.info('[permission-store] request resolved', {
          requestId,
          resolvedRequestIds,
          decision,
          nextActiveRequestId: nextActive?.requestId || null,
          queueLength: nextRequests.length,
        });
        return {
          requests: nextRequests,
          activeRequest: nextActive,
        };
      })(),
    }));
    return remaining;
  },

  clearActiveRequest: () => set({
    activeRequest: get().requests[0] || null,
  }),
}));
