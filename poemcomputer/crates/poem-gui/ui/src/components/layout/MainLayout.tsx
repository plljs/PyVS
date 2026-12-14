import { useShallow } from 'zustand/react/shallow';
import { PluginEmbedHost } from '../plugins/PluginEmbedHost';
import { MessageItem } from '../conversation/MessageItem';
import {PluginChatCards,PluginSidebarPanel} from '../plugins/PluginChatWorkspace';
import {PluginWorkspaceActions} from '../plugins/PluginWorkspaceActions';
import {takePluginResources} from '../../utils/pluginWorkspace';
import {pluginUiBlocks,type PluginUiBlock} from '../../utils/pluginUiBlocks';
import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import {PluginPermissionPrompt} from '../plugins/PluginPermissionPrompt';
import { PluginWorkbench } from '../plugins/PluginWorkbench';
import { loadPluginCatalog, type InstalledExtension } from '../../utils/pluginCatalog';
import { pagePlugins } from '../../utils/pluginNavigation';
import { PluginWorkspaceScope } from '../../utils/pluginWorkspaceScope';
import { useConfigStore } from '../../stores/useConfigStore';
import { ResourceWorkspace, discardResourceDraft } from './ResourceWorkspace';
import type { ResourceSelection } from '../../utils/resourceLinks';
import { useUIStore } from '../../stores/useUIStore';
import { usePermissionStore, type PermissionSubmission } from '../../stores/usePermissionStore';
import { Sidebar } from '../sidebar/Sidebar';
import { ConversationView } from '../conversation/ConversationView';
import { InputComposer } from '../input/InputComposer';
import { StatusBar } from '../common/StatusBar';
const SettingsModal = lazy(() => import('../settings/SettingsModal').then(module => ({ default: module.SettingsModal })));
import { PermissionModal } from '../common/PermissionModal';
import { ExportDialog } from '../common/ExportDialog';
import { TitleBar } from '../common/TitleBar';
import { ClipboardPermissionDialog } from '../common/ClipboardPermissionDialog';
import { subscribeClipboardPermissionRequest } from '../../services/clipboardService';
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { AskUserQuestionModal, type AskUserQuestionRequest } from '../common/AskUserQuestionModal';
import { useSessionStore } from '../../stores/useSessionStore';
import { ShortcutHelp } from '../common/ShortcutHelp';
import { ProductRail, type ProductId } from './ProductRail';
import { Palette, FlaskConical } from 'lucide-react';
import { usePanelStore } from '../../stores/usePanelStore';
import { WorkspaceTabs } from './WorkspaceTabs';
import { ResizableWorkspace } from './ResizableWorkspace';
import { DetailTabs, type DetailTab } from './DetailTabs';
import { FileChangesWorkspace, type FileChangesSelection } from './FileChangesWorkspace';
import { SubagentWorkspace } from './SubagentWorkspace';
import type { ChildAgentStatus } from '../sidebar/SubagentTree';


// 这些请求由设置页里的操作触发并阻塞等待用户点击（插件请求、MCP 授权），
// 设置页打开时也必须显示，否则后端永远等不到回应，设置页看起来卡死。
const showsOverSettings = (request?: { workerName?: string | null; requestId?: string | null } | null): boolean =>
  !!request && (request.workerName?.startsWith('plugin:') === true || request.requestId?.startsWith('mcp-consent:') === true);

export function MainLayout() {
  useLocaleRefresh();
  const [pluginItems, setPluginItems] = useState<InstalledExtension[]>([]);
  const workspace = useConfigStore(state=>state.config?.working_directory);
  const navigationScope = useRef(new PluginWorkspaceScope(workspace || ''));
  navigationScope.current.sync(workspace || '');
  const catalogGeneration = useRef(0);
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen('plugin-catalog-changed', () => {
      if (!disposed) window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
    }).then(unlisten => {
      if (disposed) unlisten(); else stop = unlisten;
    }).catch(error => console.warn('[plugin-catalog-events]', error));
    return () => { disposed = true; stop?.(); };
  }, []);
  useEffect(()=>{
    const scope=navigationScope.current;scope.mount();setPluginItems([]);
    const refresh=async()=>{
      const generation=++catalogGeneration.current,token=scope.capture();
      const current=()=>generation===catalogGeneration.current&&scope.isCurrent(token,useConfigStore.getState().config?.working_directory||'');
      try{const catalog=await loadPluginCatalog();if(current())setPluginItems(pagePlugins(catalog.items));}
      catch(error){if(current()){setPluginItems([]);console.warn('[plugin-navigation]',error);}}
    };
    void refresh();window.addEventListener('poem-plugin-catalog-changed',refresh);
    return()=>{scope.unmount();++catalogGeneration.current;window.removeEventListener('poem-plugin-catalog-changed',refresh);};
  },[workspace]);
  const [activeProduct, setActiveProduct] = useState<ProductId>('PoemCode');
  const [pluginPage, setPluginPage] = useState<PluginPageRequest | null>(null);
  const [questionQueue, setQuestionQueue] = useState<AskUserQuestionRequest[]>([]);
  const questionRequest = questionQueue[0] ?? null;
  useEffect(() => {
    let disposed = false;
    let unlisten: undefined | (() => void);
    listen<AskUserQuestionRequest>('ask-user-question', (event) => {
      if (disposed) return;
      const incoming = event.payload;
      setQuestionQueue((queue) => (
        queue.some((item) => item.requestId === incoming.requestId) ? queue : [...queue, incoming]
      ));
    }).then((cleanup) => {
      if (disposed) cleanup(); else unlisten = cleanup;
    });
    // The host withdraws a question that no longer applies (for example a plugin started answering).
    let unlistenWithdrawn: undefined | (() => void);
    listen<{ requestId: string }>('ask-user-question-withdrawn', (event) => {
      if (disposed) return;
      setQuestionQueue((queue) => queue.filter((item) => item.requestId !== event.payload.requestId));
    }).then((cleanup) => {
      if (disposed) cleanup(); else unlistenWithdrawn = cleanup;
    });
    return () => { disposed = true; unlisten?.(); unlistenWithdrawn?.(); };
  }, []);
  const [showClipboardPermissionDialog, setShowClipboardPermissionDialog] = useState(false);
  const currentSessionId = useSessionStore((state) => state.currentSession?.id);
  const permissionSessions = useSessionStore((state) => state.sessions);
  const {
    sidebarCollapsed,
    showSettings,
    showPermissionDialog,
    showExportDialog,
    showShortcutHelp,
    closePermissionDialog,
    addToast,
  } = useUIStore(useShallow((s) => ({
    sidebarCollapsed: s.sidebarCollapsed,
    showSettings: s.showSettings,
    showPermissionDialog: s.showPermissionDialog,
    showExportDialog: s.showExportDialog,
    showShortcutHelp: s.showShortcutHelp,
    closePermissionDialog: s.closePermissionDialog,
    addToast: s.addToast,
  })));
  const { activeRequest, requests, submitPermissionResponse, refreshPendingPermissions, activateForSession } = usePermissionStore();
  const permissionSubmittingRef = useRef(false);
  const [permissionSubmitting, setPermissionSubmitting] = useState(false);
  const [permissionSubmissionError, setPermissionSubmissionError] = useState('');

  useEffect(() => setPermissionSubmissionError(''), [activeRequest?.requestId]);

  const handlePermission = async (submission: PermissionSubmission) => {
    if (!activeRequest || permissionSubmittingRef.current) return;
    permissionSubmittingRef.current = true;
    setPermissionSubmitting(true);
    setPermissionSubmissionError('');
    try {
      let remaining = requests.length;
      if (activeRequest) {
        remaining = await submitPermissionResponse(activeRequest.requestId, submission);
      }
      if (remaining === 0) {
        // 延迟关闭 dialog，允许后端在同一 tick 内发出的新请求被接收。
        // 如果在延迟期间有新请求到达，useEffect 会重新打开 dialog。
        setTimeout(() => {
          const currentRemaining = usePermissionStore.getState().requests.length;
          if (currentRemaining === 0) {
            closePermissionDialog();
          }
        }, 150);
      } else {
        // 保持对话框打开并前进到下一个排队的请求。
        usePermissionStore.getState().activateForSession(currentSessionId || null);
        useUIStore.getState().setShowPermissionDialog(true);
      }
    } catch (error) {
      setPermissionSubmissionError(formatInvokeError(error));
      console.error('[permission] submit failed; keeping request queue open', error);
      await refreshPendingPermissions().catch((refreshError) => {
        console.warn('[permission] refresh after submit failure failed', refreshError);
      });
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally {
      permissionSubmittingRef.current = false;
      setPermissionSubmitting(false);
    }
  };

  const normalizePermissionSessionId = (sessionId?: string | null) => {
    const normalized = sessionId?.trim();
    if (!normalized || normalized === 'gui' || normalized === 'global') return null;
    return normalized;
  };

  useEffect(() => {
    return subscribeClipboardPermissionRequest(() => {
      setShowClipboardPermissionDialog(true);
    });
  }, []);

  useEffect(() => {
    refreshPendingPermissions().catch((error) => {
      console.warn('[permission] refresh pending failed', error);
    });
  }, [refreshPendingPermissions]);

  useEffect(() => {
    activateForSession(currentSessionId || null);
  }, [activateForSession, currentSessionId, requests.length]);

  // 追踪 showSettings 的前一状态，用于检测设置面板关闭事件。
  const prevShowSettingsRef = useRef(showSettings);

  useEffect(() => {
    const requestSessionId = normalizePermissionSessionId(activeRequest?.sessionId);
    const visibleForSession = activeRequest && (!requestSessionId || requestSessionId === currentSessionId);

    // 在检查前一状态后立即更新 ref（下次 render 时 dialog effect 会读取当前值）
    const wasShowingSettings = prevShowSettingsRef.current;
    prevShowSettingsRef.current = showSettings;

    // 设置面板打开时不改变 dialog 状态
    if (showSettings && !showsOverSettings(activeRequest)) return;

    // 设置面板刚关闭（showSettings 从 true→false）：如果有 pending requests，恢复 dialog
    if (!showSettings && wasShowingSettings && requests.length > 0) {
      if (!activeRequest) {
        activateForSession(currentSessionId || null);
      }
      useUIStore.getState().setShowPermissionDialog(true);
      return;
    }

    if (requests.length === 0) {
      // 不立即关闭——等待短暂延迟确认确实没有新请求到达
      // （permission-request 事件可能在同一 tick 内到达）
      const timer = setTimeout(() => {
        const latestRequests = usePermissionStore.getState().requests;
        if (latestRequests.length === 0) {
          useUIStore.getState().setShowPermissionDialog(false);
        }
      }, 200);
      return () => clearTimeout(timer);
    } else if (!activeRequest) {
      activateForSession(currentSessionId || null);
      useUIStore.getState().setShowPermissionDialog(true);
    } else if (visibleForSession) {
      useUIStore.getState().setShowPermissionDialog(true);
    }
  }, [activeRequest, activeRequest?.requestId, currentSessionId, requests.length, showSettings]);

  useEffect(()=>{
    setPluginPage(current=>{
      if(!current)return null;
      const item=pluginItems.find(item=>item.id===current.pluginId&&item.ui?.route===current.route);
      return item ? {...current,title:item.ui?.title||item.name,description:item.description,capabilities:item.capabilities,ui:item.ui,version:item.version,source:item.source} : null;
    });
  },[pluginItems]);
  useEffect(() => {
    const scope=navigationScope.current,token=scope.capture();
    const handlePluginNavigation = (event: Event) => {
      if(!scope.isCurrent(token,useConfigStore.getState().config?.working_directory||''))return;
      const detail=(event as CustomEvent<{pluginId?:string;route?:string}>).detail;
      if((detail?.route==='PoemCode'||detail?.route==='PoemDesign'||detail?.route==='PoemScience')&&!pluginItems.some(item=>item.id===detail?.pluginId&&item.ui?.route===detail?.route)){setPluginPage(null);setActiveProduct(detail.route);useUIStore.getState().closeSettings();return;}
      const item=pluginItems.find(item=>item.id===detail?.pluginId&&item.ui?.route===detail?.route);
      if(!item){addToast({type:'error',message:translateCurrent("ui.text.d8211a67fd72")});return;}
      setPluginPage({pluginId:item.id,route:item.ui!.route!,title:item.ui?.title||item.name,description:item.description,capabilities:item.capabilities,ui:item.ui,version:item.version,source:item.source});
      useUIStore.getState().closeSettings();
    };
    window.addEventListener('poem-plugin-navigate',handlePluginNavigation);
    return()=>window.removeEventListener('poem-plugin-navigate',handlePluginNavigation);
  },[pluginItems,addToast,workspace]);

  return (
    <>
      <PluginPermissionPrompt/>
      <div className="h-screen flex flex-col overflow-hidden text-text-primary" style={{ background: 'transparent' }}>
        <TitleBar />
        {showSettings && <Suspense fallback={<div role="status" className="flex-1 grid place-items-center">{translateCurrent("ui.text.69ede7ee4172")}</div>}><SettingsModal onClose={() => useUIStore.getState().closeSettings()} /></Suspense>}
        <div className="flex min-h-0 flex-1 overflow-hidden" style={{ display: showSettings ? 'none' : undefined }} inert={showSettings}>
          <ProductRail activeProduct={activeProduct} activePlugin={pluginPage?.pluginId} plugins={pluginItems} onSelect={id=>{setPluginPage(null);setActiveProduct(id);}} onPluginSelect={item=>window.dispatchEvent(new CustomEvent('poem-plugin-navigate',{detail:{pluginId:item.id,route:item.ui?.route}}))} />
          {activeProduct === 'PoemCode' && !pluginPage && (
            <Sidebar
              activeProduct={activeProduct}
              className={`app-sidebar ${
                sidebarCollapsed
                  ? 'w-[52px] min-w-[52px] max-w-[52px]'
                  : 'w-sidebar min-w-sidebar max-w-sidebar'
              }`}
            />
          )}

          <main
            data-active-product={activeProduct}
            className="app-workspace flex-1 flex min-h-0 min-w-0 flex-col overflow-hidden"
            style={{
              background: 'color-mix(in srgb, var(--color-bg-canvas) 84%, transparent)',
              boxShadow: '-4px 0 20px color-mix(in srgb, #000 0.08, transparent)',
              backdropFilter: 'var(--glass-blur)',
              WebkitBackdropFilter: 'blur(12px)',
            }}
          >
            {pluginPage?.ui?.embed?.exe ? (
              <PluginEmbedHost key={pluginPage.pluginId} pluginId={pluginPage.pluginId} title={pluginPage.title} />
            ) : pluginPage ? (
              <PluginWorkbench key={`${workspace}:${pluginPage.pluginId}:${pluginPage.version}:${pluginPage.source}:${pluginPage.ui?.entry}`} chatWorkspace={<div className="chat-workspace flex min-h-0 flex-1 flex-col"><MainPanelContent/></div>} pluginId={pluginPage.pluginId} title={pluginPage.title} onClose={() => {setPluginPage(null);setActiveProduct('PoemCode');}}><PluginPageHost page={pluginPage} onClose={() => setPluginPage(null)} /></PluginWorkbench>
            ) : (
              <>
                <div className={activeProduct === 'PoemCode' ? 'chat-workspace flex min-h-0 flex-1 flex-col' : 'hidden'}>
                    <MainPanelContent />
                </div>
                {activeProduct !== 'PoemCode' && (
                  <ProductPlaceholder product={activeProduct} />
                )}
              </>
            )}
          </main>
        </div>
      </div>

      {/* Phase 5: 权限请求弹窗 */}
      {(!showSettings || showsOverSettings(activeRequest)) && showPermissionDialog && activeRequest && (
        <PermissionModal
          request={activeRequest}
          queueLength={requests.length}
          queue={requests}
          sessionTitle={permissionSessions.find(session => session.id === activeRequest.sessionId)?.title}
          submitting={permissionSubmitting}
          submissionError={permissionSubmissionError}
          onAllow={() => handlePermission({ decision: 'allow' })}
          onAllowSession={() => handlePermission({ decision: 'allow_session' })}
          onAllowPoemSession={() => handlePermission({ decision: 'allow_poem_session' })}
          onAllowGlobalPoemSession={() => handlePermission({ decision: 'allow_global_poem_session' })}
          onApplySuggestions={() => handlePermission({ decision: 'apply_suggestions' })}
          onDeny={(feedback) => handlePermission({ decision: 'deny', feedback })}
          onAlwaysAllow={(editedRule) => handlePermission({ decision: 'always_allow', editedRule })}
          onLater={closePermissionDialog}
        />
      )}
      {!showSettings && questionRequest && (
        <AskUserQuestionModal
          key={questionRequest.requestId}
          request={questionRequest}
          onClose={() => {
            const closedId = questionRequest.requestId;
            setQuestionQueue((queue) => queue.filter((item) => item.requestId !== closedId));
          }}
        />
      )}

      {/* Phase 5: 导出对话弹窗 */}
      {!showSettings && showExportDialog && (
        <ExportDialog onClose={() => useUIStore.getState().closeExportDialog()} />
      )}
      {!showSettings && showShortcutHelp && (
        <ShortcutHelp onClose={() => useUIStore.getState().closeShortcutHelp()} />
      )}

      {!showSettings && showClipboardPermissionDialog && (
        <ClipboardPermissionDialog onClose={() => setShowClipboardPermissionDialog(false)} />
      )}
    </>
  );
}

type PluginPageRequest = {
  pluginId: string;
  route: string;
  title: string;
  description?: string;
  version?: string;
  source?: string;
  capabilities: string[];
  ui?: PluginUiDeclaration;
};


type PluginUiDeclaration = { entry?: string; embed?: { exe?: string }; route?: string; title?: string; icon?: string; navigation?: string; blocks?: PluginUiBlock[] };

function PluginPageHost({ page, onClose }: { page: PluginPageRequest; onClose: () => void }) {
  useLocaleRefresh();
  const executeAction = (block: PluginUiBlock) => {
    if (block.action === 'open-settings') {
      useUIStore.getState().openSettings();
    } else if (block.action === 'refresh-catalog') {
      window.dispatchEvent(new CustomEvent('poem-plugin-catalog-changed'));
    } else if (block.action === 'open-route' && block.route) {
      window.dispatchEvent(new CustomEvent('poem-plugin-navigate', {
        detail: { pluginId: page.pluginId, route: block.route, title: block.label || block.route },
      }));
    }
  };
  const blocks = pluginUiBlocks(page.ui?.blocks);
  return (
    <section className="flex min-h-0 flex-1 flex-col p-6" data-plugin-route={page.route}>
      <div className="mx-auto flex w-full max-w-4xl min-h-0 flex-1 flex-col overflow-y-auto rounded-2xl border p-6" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-secondary)' }}>
        <div className="flex items-start justify-between gap-4">
          <div>
            <p className="text-xs uppercase tracking-wider opacity-60">{translateCurrent("ui.text.ea3bfaeb525b")} {page.pluginId}</p>
            <h1 className="mt-2 text-2xl font-semibold">{page.title}</h1>
            {page.description && <p className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{page.description}</p>}
          </div>
          <button type="button" onClick={onClose} className="rounded-lg px-3 py-2 text-sm" style={{ background: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.b30fbd1aff2a")}</button>
        </div>
        {blocks.length > 0 ? <div className="mt-6 grid gap-4 md:grid-cols-2">{blocks.map((block, index) => {
          if (block.type === 'heading') return <h2 key={index} className="md:col-span-2 text-lg font-semibold">{block.text}</h2>;
          if (block.type === 'text') return <p key={index} className="md:col-span-2 whitespace-pre-wrap text-sm" style={{ color: 'var(--color-text-secondary)' }}>{block.text}</p>;
          if (block.type === 'stat') return <div key={index} className="rounded-xl border p-4" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-main)' }}><p className="text-xs opacity-60">{block.label}</p><p className="mt-2 text-2xl font-semibold">{block.value}</p></div>;
          if (block.type === 'link') return <a key={index} href={block.url} target="_blank" rel="noreferrer" className="rounded-xl border p-4 text-sm" style={{ borderColor: 'var(--color-border)', color: 'var(--color-accent)', background: 'var(--color-bg-main)' }}>{block.label}</a>;
          return <button key={index} type="button" onClick={() => executeAction(block)} className="rounded-xl border p-4 text-left text-sm" style={{ borderColor: 'var(--color-border)', color: 'var(--color-accent)', background: 'var(--color-bg-main)' }}>{block.label}</button>;
        })}</div> : <div className="mt-6 rounded-xl border p-5" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-main)' }}><h2 className="text-base font-medium">{translateCurrent("ui.text.1ce1718fc002")}</h2><p className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.f4013410af2a")}</p></div>}
        {page.capabilities.length > 0 && <div className="mt-6 flex flex-wrap gap-2">{page.capabilities.map(capability => <span key={capability} className="rounded px-2 py-1 text-xs" style={{ background: 'var(--color-bg-main)', color: 'var(--color-accent)' }}>{capability}</span>)}</div>}
      </div>
    </section>
  );
}

function ProductPlaceholder({ product }: { product: Exclude<ProductId, 'PoemCode'> }) {
  useLocaleRefresh();
  const Icon = product === 'PoemDesign' ? Palette : FlaskConical;
  return (
    <div className="product-placeholder flex min-h-0 flex-1 flex-col items-center justify-center text-center">
      <div className="product-placeholder-icon mb-4 rounded-2xl p-5"><Icon className="h-10 w-10" /></div>
      <h2 className="text-xl font-semibold" style={{ color: 'var(--color-text-primary)' }}>{product}</h2>
      <p className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.e2ced3befd55")}</p>
    </div>
  );
}

/** 右侧面板的独立消息列表（不复用全局 ConversationView） */
function PanelMessageList({ panelId }: { panelId: string }) {
  useLocaleRefresh();
  const panel = usePanelStore((s) => s.panels.find(p => p.id === panelId));
  const activate = usePanelStore((s) => s.activatePanel);
  const title = panel?.title || translateCurrent("ui.text.3c8c5939d685");
  const messages = panel?.messages || [];
  const isQuerying = panel?.isQuerying || false;

  return (
    <div
      className="flex flex-col min-h-0 cursor-pointer"
      onClick={() => activate(panelId)}
      title={translateCurrent("ui.text.99d5259c5561")}
    >
      {/* 面板标题 */}
      <div className="workspace-pane-header flex items-center justify-between px-3 text-xs panel-secondary-header" style={{ backgroundColor: 'var(--color-bg-tertiary)' }}>
        <span className="truncate" style={{ color: 'var(--color-text-primary)' }}>{title}</span>
        {isQuerying && <span className="ml-2 inline-block h-1.5 w-1.5 animate-pulse rounded-full" style={{ backgroundColor: 'var(--color-accent)' }} />}
      </div>
      {/* 消息列表 */}
      <div className="flex-1 min-h-0 overflow-y-auto p-3 space-y-2 text-sm">
        {messages.length === 0 ? (
          <div className="flex items-center justify-center h-full text-xs" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.98b9751bbf85")}</div>
        ) : (
          messages.map(m => (
            <MessageItem key={m.id} message={m} readOnly sessionId={panel?.sessionId || undefined} />
          ))
        )}
        {panel?.sessionId&&<PluginChatCards sessionId={panel.sessionId}/>}
      </div>
    </div>
  );
}

/**
 * 浏览器标签模型：
 * - 单个可见面板时：激活标签独占主区域（完整 ConversationView）
 * - 显式分屏时：激活标签 | 分屏标签（可手动调整宽度）
 */
function MainPanelContent() {
  useLocaleRefresh();
  const panels = usePanelStore((s) => s.panels);
  const activePanelId = usePanelStore((s) => s.activePanelId);
  const splitPanelId = usePanelStore((s) => s.splitPanelId);
  const panelSizes = usePanelStore((s) => s.panelSizes);
  const setPanelSize = usePanelStore((s) => s.setPanelSize);
  const [detailRatio, setDetailRatio] = useState(0.5);
  const [subagentOpenRevisions, setSubagentOpenRevisions] = useState<Record<string, number>>({});
  const [subagentBySession, setSubagentBySession] = useState<Record<string, ChildAgentStatus>>({});

  const [detailModeBySession, setDetailModeBySession] = useState<Record<string, 'changes' | 'agent' | 'resource'>>({});
  const [resourcesBySession,setResourcesBySession]=useState<Record<string,ResourceSelection[]>>({});
  const [activeResourceBySession,setActiveResourceBySession]=useState<Record<string,string>>({});
  const dirtyResources=useRef(new Set<string>());
  const onResourceDirty=useCallback((id:string,dirty:boolean)=>{if(dirty)dirtyResources.current.add(id);else dirtyResources.current.delete(id);},[]);
  useEffect(()=>{
    const open=(event:Event)=>{const resource=(event as CustomEvent<ResourceSelection>).detail;if(!resource?.sessionId||!resource.target)return;
      setResourcesBySession(current=>({...current,[resource.sessionId]:[...(current[resource.sessionId]||[]).filter(entry=>entry.id!==resource.id),resource]}));
      setActiveResourceBySession(current=>({...current,[resource.sessionId]:resource.id}));
      setDetailModeBySession(current=>({...current,[resource.sessionId]:'resource'}));
    };
    window.addEventListener('poemai:open-resource',open);const flush=()=>takePluginResources().forEach(resource=>open(new CustomEvent('poemai:open-resource',{detail:resource})));window.addEventListener('poem-plugin-resource-ready',flush);flush();return()=>{window.removeEventListener('poemai:open-resource',open);window.removeEventListener('poem-plugin-resource-ready',flush);};
  },[]);
  useEffect(()=>{
    const rename=(event:Event)=>{const {id,title}=(event as CustomEvent<{id:string;title:string}>).detail;setResourcesBySession(current=>Object.fromEntries(Object.entries(current).map(([session,resources])=>[session,resources.map(resource=>resource.id===id?{...resource,title}:resource)])));};
    window.addEventListener('poem-plugin-panel-title',rename);return()=>window.removeEventListener('poem-plugin-panel-title',rename);
  },[]);
  const [changesBySession, setChangesBySession] = useState<Record<string, FileChangesSelection>>({});
  useEffect(() => {
    const handleChanges = (event: Event) => {
      const detail = (event as CustomEvent<FileChangesSelection>).detail;
      if (!detail?.sessionId || !detail.files?.length) return;
      setChangesBySession(current => ({ ...current, [detail.sessionId]: detail }));
      setDetailModeBySession(current => ({ ...current, [detail.sessionId]: 'changes' }));
    };
    const updateChanges = (event: Event) => {
      const detail = (event as CustomEvent<FileChangesSelection>).detail;
      if (!detail?.sessionId || !detail.files?.length) return;
      setChangesBySession(current => {
        const selected = current[detail.sessionId];
        if (!selected || selected.messageId !== detail.messageId) return current;
        return { ...current, [detail.sessionId]: { ...selected, files: detail.files } };
      });
    };
    window.addEventListener('poemai:open-file-changes', handleChanges);
    window.addEventListener('poemai:update-file-changes', updateChanges);
    return () => { window.removeEventListener('poemai:open-file-changes', handleChanges); window.removeEventListener('poemai:update-file-changes', updateChanges); };
  }, []);

  useEffect(() => {
    const handleOpen = (event: Event) => {
      const detail = (event as CustomEvent<{ agent?: ChildAgentStatus; parentSessionId?: string }>).detail;
      if (!detail?.agent || !detail.parentSessionId) return;
      setSubagentOpenRevisions(current => ({ ...current, [detail.parentSessionId!]: (current[detail.parentSessionId!] || 0) + 1 }));
      setSubagentBySession((current) => ({ ...current, [detail.parentSessionId!]: detail.agent! }));
      setDetailModeBySession(current => ({ ...current, [detail.parentSessionId!]: 'agent' }));
    };
    window.addEventListener('poemai:open-subagent', handleOpen);
    return () => window.removeEventListener('poemai:open-subagent', handleOpen);
  }, []);

  useEffect(() => {
    const handleDetailAction=(event:Event)=>{
      const {sessionId,kind,action,resourceId}=(event as CustomEvent<{resourceId?:string;sessionId:string;kind:'agent'|'changes'|'resource';action:string}>).detail||{};
      if(!sessionId||!['agent','changes','resource'].includes(kind)||!['current','others','all'].includes(action))return;
      const active=resourceId || activeResourceBySession[sessionId];
      if(kind==='resource'&&action==='others'&&active)setActiveResourceBySession(current=>({...current,[sessionId]:active}));
      const removing=(resourcesBySession[sessionId]||[]).filter(resource=>action==='all'||(action==='others'&&(kind!=='resource'||resource.id!==active))||(action==='current'&&kind==='resource'&&resource.id===active));
      if(removing.some(resource=>dirtyResources.current.has(resource.id))&&!window.confirm(translateCurrent("ui.text.44da0899c921")))return;
      setResourcesBySession(current=>({...current,[sessionId]:(current[sessionId]||[]).filter(resource=>!removing.some(entry=>entry.id===resource.id))}));
      removing.forEach(resource=>{dirtyResources.current.delete(resource.id);discardResourceDraft(resource.id);});
      if(action==='all'||(action==='current'&&kind==='agent')||(action==='others'&&kind!=='agent'))setSubagentBySession(current=>{const next={...current};delete next[sessionId];return next;});
      if(action==='all'||(action==='current'&&kind==='changes')||(action==='others'&&kind!=='changes'))setChangesBySession(current=>{const next={...current};delete next[sessionId];return next;});
      setDetailModeBySession(current=>({...current,[sessionId]:action==='others'?kind:kind==='agent'?'changes':kind==='changes'?'agent':'resource'}));
    };
    window.addEventListener('poemai:detail-action',handleDetailAction);return()=>window.removeEventListener('poemai:detail-action',handleDetailAction);
  },[resourcesBySession,activeResourceBySession]);

  // 派生可见面板：主面板 + 可选分屏面板。必须用 useMemo，否则每次渲染返回新数组会触发 #185 死循环。
  const visiblePanels = useMemo(() => {
    const active = panels.find((p) => p.id === activePanelId && !p.detached);
    const split = splitPanelId ? panels.find((p) => p.id === splitPanelId && !p.detached) : undefined;
    const result = [];
    if (active) result.push(active);
    if (split && split.id !== active?.id) result.push(split);
    return result;
  }, [panels, activePanelId, splitPanelId]);

  const primaryPanel = visiblePanels[0];
  const selectedSubagent = primaryPanel?.sessionId ? subagentBySession[primaryPanel.sessionId] : undefined;

  const selectedChanges = primaryPanel?.sessionId ? changesBySession[primaryPanel.sessionId] : undefined;
  const detailSessionId = primaryPanel?.sessionId || '';
  const resources=resourcesBySession[detailSessionId]||[];
  const activeResource=resources.find(resource=>resource.id===activeResourceBySession[detailSessionId])||resources[resources.length-1];
  const preferredMode=detailModeBySession[detailSessionId];
  const detailMode=preferredMode==='resource'&&activeResource?'resource':preferredMode==='agent'&&selectedSubagent?'agent':preferredMode==='changes'&&selectedChanges?'changes':activeResource?'resource':selectedChanges?'changes':'agent';
  const closeResource=(id:string)=>{
    if(dirtyResources.current.has(id)&&!window.confirm(translateCurrent("ui.text.9d8393965daa")))return;
    dirtyResources.current.delete(id);discardResourceDraft(id);
    setResourcesBySession(current=>({...current,[detailSessionId]:(current[detailSessionId]||[]).filter(resource=>resource.id!==id)}));
  };
  const closeDetail=(kind:'agent'|'changes'|'resource')=>{
    if(kind==='resource'){if(activeResource)closeResource(activeResource.id);return;}
    if(kind==='changes')setChangesBySession(current=>{const next={...current};delete next[detailSessionId];return next;});
    else setSubagentBySession(current=>{const next={...current};delete next[detailSessionId];return next;});
    setDetailModeBySession(current=>({...current,[detailSessionId]:resources.length?'resource':kind==='agent'?'changes':'agent'}));
  };
  const detailTabs: DetailTab[] = [
    ...resources.map(resource => ({ id: resource.id, kind: 'resource' as const, title: resource.title, path: resource.target, web: resource.kind === 'web',
      onSelect: () => { setActiveResourceBySession(current => ({ ...current, [detailSessionId]: resource.id })); setDetailModeBySession(current => ({ ...current, [detailSessionId]: 'resource' })); },
      onClose: () => closeResource(resource.id) })),
    ...(selectedSubagent ? [{ id: 'agent', kind: 'agent' as const, title: selectedSubagent.name,
      onSelect: () => setDetailModeBySession(current => ({ ...current, [detailSessionId]: 'agent' })), onClose: () => closeDetail('agent') }] : []),
    ...(selectedChanges ? [{ id: 'changes', kind: 'changes' as const, title: translateCurrent('changes.review.title'),
      onSelect: () => setDetailModeBySession(current => ({ ...current, [detailSessionId]: 'changes' })), onClose: () => closeDetail('changes') }] : []),
  ];
  const detailPanel=detailTabs.length>0&&detailSessionId?<section className="flex min-h-0 min-w-0 flex-1 flex-col" aria-label={translateCurrent("ui.text.a61147034cfc")} data-detail-session={detailSessionId} data-detail-kind={detailMode}>
    <DetailTabs tabs={detailTabs} activeId={detailMode === 'resource' ? activeResource?.id || '' : detailMode}
      onCloseAll={() => window.dispatchEvent(new CustomEvent('poemai:detail-action', { detail: { sessionId: detailSessionId, kind: detailMode, action: 'all' } }))} />
    {selectedChanges&&<div role="tabpanel" hidden={detailMode!=='changes'} className={detailMode==='changes'?'flex min-h-0 flex-1':'hidden'}><FileChangesWorkspace key={`${selectedChanges.sessionId}:${selectedChanges.messageId}:${selectedChanges.selectedPath}`} selection={selectedChanges} onClose={()=>closeDetail('changes')}/></div>}
    {selectedSubagent&&<div role="tabpanel" hidden={detailMode!=='agent'} className={detailMode==='agent'?'flex min-h-0 flex-1':'hidden'}><SubagentWorkspace key={detailSessionId} parentSessionId={detailSessionId} initialAgent={selectedSubagent} openRevision={subagentOpenRevisions[detailSessionId]} onClose={()=>closeDetail('agent')}/></div>}
    {resources.map(resource=><div key={`${resource.sessionId}:${resource.id}`} role="tabpanel" hidden={detailMode!=='resource'||resource.id!==activeResource?.id} className={detailMode==='resource'&&resource.id===activeResource?.id?'flex min-h-0 flex-1':'hidden'}>{resource.kind==='plugin'?<PluginSidebarPanel resource={resource}/>:<ResourceWorkspace resource={resource} onDirtyChange={onResourceDirty}/>}</div>)}
  </section>:null;

  const secondaryPanel = visiblePanels[1];
  const secondaryContent = detailPanel || (secondaryPanel ? <PanelMessageList panelId={secondaryPanel.id} /> : null);
  const splitRatio = primaryPanel ? panelSizes[primaryPanel.id] ?? 0.5 : 0.5;

  return (
    <>
      <PluginWorkspaceActions/>
      <ResizableWorkspace
        ratio={detailPanel ? detailRatio : splitRatio}
        onRatioChange={value => {
          if (detailPanel) setDetailRatio(value);
          else if (primaryPanel) setPanelSize(primaryPanel.id, value);
        }}
        primary={<>
          <WorkspaceTabs />
          <ConversationView className="min-h-0 flex-1 overflow-hidden" />
          <div className="composer-shell shrink-0">
            <InputComposer className="w-full px-5 pb-3 pt-2" />
          </div>
        </>}
        secondary={secondaryContent}
      />
      <StatusBar className="glass-bar h-[50px] shrink-0" />
    </>
  );
}
