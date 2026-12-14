import { create } from 'zustand';

interface SearchResult {
  session_id: string;
  session_title: string;
  working_directory: string;
  message_id: string;
  role: string;
  source: string;
  match_index: number;
  content_preview: string;
  timestamp: number;
}

export type SearchScope = 'answer' | 'question' | 'thinking' | 'tool_call' | 'todo';
export type SearchSortMode = 'time' | 'title' | 'working_directory' | 'working_directory_time';
/** Built-in tab ids; UI plugins contribute more, so any string is accepted at runtime. */
export type BuiltinSettingsTab = 'memory' | 'appearance' | 'general' | 'api' | 'language' | 'plugins' | 'permissions' | 'security' | 'usage' | 'agents' | 'prompts' | 'cache';
export type SettingsTab = BuiltinSettingsTab | (string & {});

interface UIState {
  sidebarCollapsed: boolean;
  inspectorVisible: boolean;
  showSettings: boolean;
  settingsTab: SettingsTab;
  showShortcutHelp: boolean;
  showPermissionDialog: boolean;
  showExportDialog: boolean;
  showRewindDialog: boolean;
  rewindTargetMessageId: string | null;
  showAboutDialog: boolean;
  theme: 'light' | 'dark' | 'system';
  activeTab: string;

  // Toast 通知
  toasts: Toast[];

  // 搜索结果
  searchPanelOpen: boolean;
  searchQuery: string;
  searchLoading: boolean;
  searchResults: SearchResult[];
  searchScopes: SearchScope[];
  searchSortMode: SearchSortMode;

  // 操作
  toggleSidebar: () => void;
  setSidebarCollapsed: (collapsed: boolean) => void;
  toggleInspector: () => void;
  openSettings: (tab?: SettingsTab) => void;
  pluginDialog: { pluginId: string } | null;
  openPluginDialog: (pluginId: string) => void;
  closePluginDialog: () => void;
  closeSettings: () => void;
  // 深链接：打开设置 → 插件/MCP 面板，并对指定服务器弹出授权（或撤销）确认框。
  // 私有桌面无法启动（如 UWP 应用）时，询问用户如何继续。
  pendingMcpConsent: { name: string; action: 'grant' | 'revoke' | 'approve' } | null;
  requestMcpConsent: (name: string, action?: 'grant' | 'revoke' | 'approve') => void;
  clearPendingMcpConsent: () => void;
  setActiveTab: (tab: string) => void;
  setTheme: (theme: 'light' | 'dark' | 'system') => void;
  setShowPermissionDialog: (show: boolean) => void;
  closePermissionDialog: () => void;
  openExportDialog: () => void;
  closeExportDialog: () => void;
  openRewindDialog: () => void;
  openRewindDialogFor: (messageId: string) => void;
  closeRewindDialog: () => void;
  openShortcutHelp: () => void;
  closeShortcutHelp: () => void;
  openAboutDialog: () => void;
  closeAboutDialog: () => void;

  // Toast 操作
  addToast: (toast: Omit<Toast, 'id'>) => void;
  removeToast: (id: string) => void;

  // 搜索操作
  setSearchPanelOpen: (open: boolean) => void;
  setSearchQuery: (query: string) => void;
  setSearchLoading: (loading: boolean) => void;
  setSearchResults: (results: SearchResult[]) => void;
  setSearchScopes: (scopes: SearchScope[]) => void;
  setSearchSortMode: (mode: SearchSortMode) => void;
  clearSearchResults: () => void;
}

export interface Toast {
  id: string;
  type: 'success' | 'error' | 'warning' | 'info';
  message: string;
  duration?: number;
  /** 可点击的操作按钮，例如“授权…”。 */
  action?: { label: string; onClick: () => void };
}

export const useUIStore = create<UIState>((set, get) => ({
  sidebarCollapsed: false,
  inspectorVisible: true,
  showSettings: false,
  settingsTab: 'general',
  showShortcutHelp: false,
  showPermissionDialog: false,
  showExportDialog: false,
  showRewindDialog: false,
  rewindTargetMessageId: null,
  theme: 'system',
  activeTab: 'chat',
  toasts: [],
  searchPanelOpen: false,
  searchQuery: '',
  searchLoading: false,
  searchResults: [],
  searchScopes: ['answer', 'question', 'thinking', 'tool_call', 'todo'],
  searchSortMode: 'time',

  toggleSidebar: () => set((state) => ({ sidebarCollapsed: !state.sidebarCollapsed })),
  setSidebarCollapsed: (sidebarCollapsed) => set({ sidebarCollapsed }),
  toggleInspector: () => set((state) => ({ inspectorVisible: !state.inspectorVisible })),
  openSettings: (settingsTab = 'general') => set({ showSettings: true, settingsTab }),
  pluginDialog: null,
  openPluginDialog: (pluginId) => set((state) => state.pluginDialog ? state : { pluginDialog: { pluginId } }),
  closePluginDialog: () => set({ pluginDialog: null }),
  closeSettings: () => set({ showSettings: false }),
  pendingMcpConsent: null,
  requestMcpConsent: (name, action = 'grant') => set({ showSettings: true, settingsTab: 'plugins', pendingMcpConsent: { name, action } }),
  clearPendingMcpConsent: () => set({ pendingMcpConsent: null }),
  setActiveTab: (tab) => set({ activeTab: tab }),
  setTheme: (theme) => set({ theme }),

  addToast: (toast) => {
    // 相同类型+文案的 toast 在可见期内只保留一个，避免 MCP 工具连续调用时洪泛，
    // 每条 toast 都会让所有订阅 toasts 的组件重渲染。
    const existing = get().toasts.find(t => t.type === toast.type && t.message === toast.message);
    if (existing) return;
    const id = crypto.randomUUID();
    const newToast = { ...toast, id };
    set((state) => ({ toasts: [...state.toasts, newToast].slice(-6) }));

    // 自动移除
    const duration = toast.duration || 3000;
    setTimeout(() => {
      set((state) => state.toasts.some(t => t.id === id) ? { toasts: state.toasts.filter(t => t.id !== id) } : state);
    }, duration);
  },

  removeToast: (id) => set((state) => ({
    toasts: state.toasts.filter(t => t.id !== id),
  })),

  // Phase 5: 权限对话框控制
  setShowPermissionDialog: (show) => set({ showPermissionDialog: show }),
  closePermissionDialog: () => set({ showPermissionDialog: false }),

  // Phase 5: 导出对话框控制
  openExportDialog: () => set({ showExportDialog: true }),
  closeExportDialog: () => set({ showExportDialog: false }),
  openRewindDialog: () => set({ showRewindDialog: true }),
  openRewindDialogFor: (rewindTargetMessageId) => set({
    showRewindDialog: true,
    rewindTargetMessageId,
  }),
  closeRewindDialog: () => set({
    showRewindDialog: false,
    rewindTargetMessageId: null,
  }),
  openShortcutHelp: () => set({ showShortcutHelp: true }),
  closeShortcutHelp: () => set({ showShortcutHelp: false }),
  showAboutDialog: false,
  openAboutDialog: () => set({ showAboutDialog: true }),
  closeAboutDialog: () => set({ showAboutDialog: false }),

  // Phase 4: 搜索结果管理
  setSearchPanelOpen: (open) => set({ searchPanelOpen: open }),
  setSearchQuery: (query) => set({ searchQuery: query }),
  setSearchLoading: (loading) => set({ searchLoading: loading }),
  setSearchResults: (results) => set({ searchResults: results }),
  setSearchScopes: (scopes) => set({ searchScopes: scopes }),
  setSearchSortMode: (mode) => set({ searchSortMode: mode }),
  clearSearchResults: () => set({ searchResults: [] }),
}));
