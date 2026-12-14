import { translateCurrent } from "../i18n";
import { usePanelStore } from './usePanelStore';
import { isSessionSelectionSuperseded, isCurrentSessionSelection, nextSessionSelectionRevision } from '../utils/sessionSelection';
let sessionListRefresh: Promise<void> | null = null;
let sessionListRefreshRequested = false;
let sessionSwitchRevision = 0;
let sessionListRevision = 0;
const deletedSessionIds = new Set<string>();
const knownSessions = new Map<string, Session>();
const directoryRevisions = new Map<string, number>();
const directoryWrites = new Map<string, Promise<void>>();
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { useMessageStore, Message } from './useMessageStore';
import { formatInvokeError } from '../utils/errors';
import { showError } from '../utils/toast';

export interface Session {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  agent?: string;
  status: string;
  message_count: number;
  working_directory?: string | null;
}

interface SessionState {
  sessions: Session[];
  currentSession: Session | null;
  loading: boolean;

  // 操作
  loadSessions: () => Promise<void>;
  /** Refresh list metadata without changing the active session or messages. */
  refreshSessions: () => Promise<void>;
  createSession: (title?: string, workingDirectory?: string | null) => Promise<Session>;
  switchSession: (sessionId: string) => Promise<void>;
  /** 仅更新前端 currentSession，不触发 backend switch。 */
  setCurrentSessionById: (sessionId: string | null) => void;
  rememberSession: (session: Session) => void;
  /** 调用 backend switch_session（用于需要同步工作目录等元数据时）。 */
  switchSessionBackend: (sessionId: string | null) => Promise<number | null>;
  deleteSession: (sessionId: string) => Promise<void>;
  invalidateDeletedSession: (sessionId: string) => Promise<void>;
  updateTitle: (sessionId: string, title: string) => Promise<void>;
  setSessionWorkingDirectory: (sessionId: string, workingDirectory?: string | null) => Promise<Session>;
}

export const useSessionStore = create<SessionState>((set, get) => ({
  sessions: [],
  currentSession: null,
  loading: false,

  loadSessions: async () => {
    const revision = ++sessionSwitchRevision;
    console.info('[session-store] loadSessions:start');
    set({ loading: true });
    try {
      const selection = await nextSessionSelectionRevision();
      const sessions = (await invoke<Session[]>('list_sessions')).filter(session => !deletedSessionIds.has(session.id));
      for (const session of sessions) knownSessions.set(session.id, session);
      console.info('[session-store] list_sessions:resolved', {
        count: sessions?.length || 0,
      });
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return;
      let loadedSessions = sessions || [];
      let createdEmpty = false;
      if (loadedSessions.length === 0) {
        console.info('[session-store] no sessions; creating default session');
        const created = await invoke<Session>('create_session', { title: undefined, workingDirectory: undefined, selectionRevision: selection });
        knownSessions.set(created.id, created);
        loadedSessions = [created];
        createdEmpty = true;
      }
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return;
      const currentSession = loadedSessions[0] || null;
      const historySessions = loadedSessions.filter((session) => (session.message_count > 0 || session.status === 'degraded'));
      const messages = currentSession && !createdEmpty
        ? await invoke<Message[]>('get_session_messages_by_id', { sessionId: currentSession.id }) : [];
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return;
      if (currentSession) await invoke('switch_session', { sessionId: currentSession.id, selectionRevision: selection });
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return;
      set({ sessions: historySessions, loading: false, currentSession });
      useMessageStore.getState().setMessages(messages || []);

    } catch (error) {
      if (revision !== sessionSwitchRevision || isSessionSelectionSuperseded(error)) return;
      console.error('[session-store] loadSessions:failed', error);
      showError(formatInvokeError(error, undefined));
      if (revision === sessionSwitchRevision) set({ loading: false });
    } finally {
      if (revision === sessionSwitchRevision) set({ loading: false });
    }
  },

  refreshSessions: () => {
    // Metadata refresh never replaces messages or selects a session, so it is
    // safe while a response streams. Do not drop a started/finished refresh
    // behind an older list read that may still contain an empty session.
    sessionListRefreshRequested = true;
    if (sessionListRefresh) return sessionListRefresh;
    sessionListRefresh = (async () => {
      do {
        sessionListRefreshRequested = false;
        const revision = sessionSwitchRevision;
        const listRevision = sessionListRevision;
        try {
          const sessions = (await invoke<Session[]>('list_sessions')).filter(session => !deletedSessionIds.has(session.id));
          if (revision !== sessionSwitchRevision || listRevision !== sessionListRevision) {
            sessionListRefreshRequested = true;
            continue;
          }
          for (const session of sessions) knownSessions.set(session.id, session);
          set(state => ({
            sessions: sessions.filter(session => session.message_count > 0 || session.status === 'degraded'),
            currentSession: state.currentSession
              ? sessions.find(session => session.id === state.currentSession?.id) || state.currentSession
              : null,
          }));
        } catch (error) {
          console.warn('[session-store] refreshSessions:failed', error);
        }
      } while (sessionListRefreshRequested);
    })().finally(() => {
      sessionListRefresh = null;
      if (sessionListRefreshRequested) void get().refreshSessions();
    });
    return sessionListRefresh;
  },

  createSession: async (title, workingDirectory) => {
    const revision = ++sessionSwitchRevision;
    set({ loading: false });
    try {
      console.info('[session-store] createSession:start', { title, workingDirectory });
      const selection = await nextSessionSelectionRevision();
      const session = await invoke<Session>('create_session', { title, workingDirectory, selectionRevision: selection });
      knownSessions.set(session.id, session);
      console.info('[session-store] createSession:resolved', {
        sessionId: session.id,
        title: session.title,
      });
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return session;
      set((state) => ({
        sessions: (session.message_count > 0 || session.status === 'degraded') ? [session, ...state.sessions] : state.sessions,
        currentSession: session,
      }));
      // Panel binding owns the visible message transition, after snapshotting the old panel.
      return session;
    } catch (error) {
      console.error('[session-store] createSession:failed', error);
      throw error;
    }
  },

  switchSession: async (sessionId) => {
    const revision = ++sessionSwitchRevision;
    set({ loading: false });
    try {
      console.info('[session-store] switchSession:start', { sessionId });
      const selection = await nextSessionSelectionRevision();
      const messages = await invoke<Message[]>('get_session_messages_by_id', { sessionId });
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return;
      const session = await invoke<Session>('switch_session', { sessionId, selectionRevision: selection });
      console.info('[session-store] switchSession:messages-loaded', {
        sessionId,
        messageCount: messages?.length || 0,
      });
      if (revision !== sessionSwitchRevision || !isCurrentSessionSelection(selection)) return;
      set({ currentSession: session });
      useMessageStore.getState().setMessages(messages || []);
    } catch (error) {
      if (revision !== sessionSwitchRevision || isSessionSelectionSuperseded(error)) return;
      console.error('[session-store] switchSession:failed', error);
      showError(formatInvokeError(error));
    }
  },

  rememberSession: session => { if (session?.id && !deletedSessionIds.has(session.id)) knownSessions.set(session.id, session); },

  setCurrentSessionById: (sessionId) => {
    ++sessionSwitchRevision;
    set({ loading: false });
    if (!sessionId) {
      set({ currentSession: null });
      return;
    }
    const sessions = get().sessions;
    const session = sessions.find(s => s.id === sessionId) || knownSessions.get(sessionId)
      || (get().currentSession?.id === sessionId ? get().currentSession : null);
    if (session) {
      set({ currentSession: session });
    }
  },

  switchSessionBackend: async (sessionId) => {
    try {
      const revision = await nextSessionSelectionRevision();
      if (!isCurrentSessionSelection(revision)) return null;
      const result = await invoke<Session | boolean>(sessionId ? 'switch_session' : 'clear_session_selection', { sessionId, selectionRevision: revision });
      if (!isCurrentSessionSelection(revision) || result === false) return null;
      if (result && typeof result === 'object') get().rememberSession(result);
      return revision;
    } catch (error) {
      if (!isSessionSelectionSuperseded(error)) showError(formatInvokeError(error));
      return null;
    }
  },

  deleteSession: async (sessionId) => {
    await invoke('delete_session', { sessionId });
    await get().invalidateDeletedSession(sessionId);
  },

  invalidateDeletedSession: async (sessionId) => {
    if (deletedSessionIds.has(sessionId)) return;
    deletedSessionIds.add(sessionId);
    knownSessions.delete(sessionId);
    const revision = ++sessionSwitchRevision;
    set({ loading: false });
    ++sessionListRevision;
    const previous = get();
    const wasCurrent = previous.currentSession?.id === sessionId;
    const remaining = previous.sessions.filter(session => session.id !== sessionId);
    const fallback = wasCurrent ? remaining[0] : null;
    // Deletion is already committed; no fallback failure can resurrect this ID.
    set({ sessions: remaining, currentSession: wasCurrent ? null : previous.currentSession });
    if (wasCurrent) useMessageStore.getState().setMessages([]);
    usePanelStore.getState().clearPanelsForSession(sessionId);
    if (!wasCurrent || !fallback || revision !== sessionSwitchRevision) return;
    try {
      const panel = usePanelStore.getState().findPanelBySessionId(fallback.id);
      if (panel) await usePanelStore.getState().activatePanel(panel.id);
      else await usePanelStore.getState().openSession(fallback.id);
      if (!get().currentSession) showError(translateCurrent("ui.text.4f8c990bb661"));
    } catch (error) {
      showError(translateCurrent("ui.text.52829b1aac65", { p0: formatInvokeError(error) }));
    }
  },

  updateTitle: async (sessionId, title) => {
    try {
      await invoke('update_session_title', { sessionId, title });
      ++sessionListRevision;
      set((state) => ({
        sessions: state.sessions.map(s =>
          s.id === sessionId ? { ...s, title } : s
        ),
        currentSession: state.currentSession?.id === sessionId
          ? { ...state.currentSession, title }
          : state.currentSession,
      }));
    } catch (error) {
      console.error('Failed to update title:', error);
      showError(formatInvokeError(error));
    }
  },

  setSessionWorkingDirectory: async (sessionId, workingDirectory) => {
    const revision = (directoryRevisions.get(sessionId) || 0) + 1;
    directoryRevisions.set(sessionId, revision);
    const request = (directoryWrites.get(sessionId) || Promise.resolve()).then(() => invoke<Session>('set_session_working_directory', { sessionId, workingDirectory }));
    const tail = request.then(() => undefined, () => undefined);
    directoryWrites.set(sessionId, tail);
    let session: Session;
    try { session = await request; }
    finally { if (directoryWrites.get(sessionId) === tail) directoryWrites.delete(sessionId); }
    if (deletedSessionIds.has(sessionId) || directoryRevisions.get(sessionId) !== revision) return get().sessions.find(item => item.id === sessionId) || session;
    ++sessionListRevision;
    set((state) => ({
      sessions: state.sessions.map(s => s.id === sessionId ? session : s),
      currentSession: state.currentSession?.id === sessionId ? session : state.currentSession,
    }));
    return session;
  },
}));
