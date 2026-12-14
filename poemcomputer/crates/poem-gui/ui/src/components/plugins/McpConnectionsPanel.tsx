import {PluginWorkspaceScope,type PluginWorkspaceToken} from '../../utils/pluginWorkspaceScope';
import {McpSupervisorMaintenance} from './McpSupervisorMaintenance';
import { SettingsFieldHelp, SettingsHelpIcon } from '../settings/SettingsFieldHelp';
import { useState, useEffect, useRef } from 'react';
import { useUIStore } from '../../stores/useUIStore';
import { useMessageStore } from '../../stores/useMessageStore';
import { Power, Loader2, RefreshCw, PlugZap, Unplug, ShieldAlert, ShieldCheck } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { formatInvokeError } from '../../utils/errors';
import { useI18n } from '../../i18n';
import { useConfigStore, effectiveSettingsWorkspace } from '../../stores/useConfigStore';
import { ConfirmDialog } from '../common/ConfirmDialog';

interface McpServer {
  id: string;
  name: string;
  status: string;
  type: string;
  source_path?: string;
  detail?: string;
  command?: string;
  url?: string;
  disabled?: boolean;
  tool_count?: number;
  resource_count?: number;
}

interface McpRuntimeServer {
  name: string;
  supervisor?: { state: 'retry_backoff' | 'isolated' | 'retry_ready' | 'supervisor_unavailable'; consecutiveFailures: number; failureBudget: number; retryAfterMs: number; manualRetryRequired: boolean };
  prompt_count: number;
  generation: number;
}

interface McpRuntimeSnapshot {
  owned_connection_count?: number;
  instances?: { instance_id: string; owner_id: string; server_name: string; state: string; generation: number; owned: boolean; inherited: boolean; error?: string }[];
  plugin_failures?: { plugin_id: string; stage: string; path: string; error: string }[];
  servers: McpRuntimeServer[];
  connected_count: number;
  tool_cache_entries: number;
  cached_tool_count: number;
}

/** Per-server sandbox authorization, produced by the backend (never derived in the UI). */
interface McpServerConsent {
  name: string;
  consent: 'granted' | 'needs_consent' | 'not_required';
  command_line: string;
  env_keys: string[];
  connection_blocked: boolean;
}

/** A .mcp.json server that is not loaded until the user approves it (produced by the backend). */
interface PendingProjectMcp {
  name: string;
  transport: string;
  summary: string;
}

type McpManagementSnapshot = {workspace:string;status:McpServer[];snapshot:McpRuntimeSnapshot;consents?:McpServerConsent[];pendingProject?:PendingProjectMcp[]};

const WORKSPACE_CONTEXT_PREFIX='MCP workspace context changed';
const WORKSPACE_TOAST_WINDOW_MS=30000;

// Keep the settings panel usable when a stale GUI binary is running alongside
// a newer frontend. Older binaries do not expose the combined command yet.
async function readMcpManagementSnapshot(expectedWorkspace:string):Promise<McpManagementSnapshot>{
  try {
    return await invoke<McpManagementSnapshot>('mcp_management_snapshot',{expectedWorkspace});
  } catch (error) {
    const message=String(error);
    if (!message.includes('mcp_management_snapshot') || !message.toLowerCase().includes('not found')) throw error;
    const [snapshot,status]=await Promise.all([
      invoke<McpRuntimeSnapshot>('mcp_runtime_snapshot'),
      invoke<McpServer[]>('refresh_mcp_connections'),
    ]);
    return {workspace:expectedWorkspace,status,snapshot,consents:[]};
  }
}

export function McpConnectionsPanel() {
  const { addToast } = useUIStore();
  const { t } = useI18n();
  const workspace = useConfigStore(state => state.config?.working_directory);
  const rootRef = useRef<HTMLDivElement>(null);
  const generation = useRef(0);
  const requestSequence = useRef(0);
  const operation = useRef(false);
  const operationRequest=useRef<string|null>(null);
  const hasSnapshot = useRef(false);
  const snapshotRead=useRef<{scope:PluginWorkspaceToken;manual:boolean;promise:Promise<void>}|null>(null);
  const [storedServers, setServers] = useState<McpServer[]>([]);
  const [storedRuntimeSnapshot, setRuntimeSnapshot] = useState<McpRuntimeSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [operatingServer, setOperatingServer] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [snapshotWorkspace,setSnapshotWorkspace]=useState<string|undefined>(undefined);
  // Last "workspace context changed" error from snapshot/connect/toggle, shown with the workspace value in use.
  const [contextError,setContextError]=useState<string|null>(null);
  // Error toasts are throttled per error text: at most one per WORKSPACE_TOAST_WINDOW_MS.
  const lastErrorToast=useRef<Map<string,number>>(new Map());
  const toastErrorOnce=(errorText:string,toast:{type:'error'|'info';message:string})=>{
    const now=Date.now(),last=lastErrorToast.current.get(errorText);
    if(last!==undefined&&now-last<WORKSPACE_TOAST_WINDOW_MS)return;
    lastErrorToast.current.set(errorText,now);
    addToast(toast);
  };
  const noteContextError=(message:string)=>{if(message.includes(WORKSPACE_CONTEXT_PREFIX))setContextError(message);};
  const workspaceScope=useRef(new PluginWorkspaceScope(workspace??''));workspaceScope.current.sync(workspace??'');
  const isCurrentScope=(token:PluginWorkspaceToken)=>workspaceScope.current.isCurrent(token,useConfigStore.getState().config?.working_directory??'');
  const [consents, setConsents] = useState<McpServerConsent[]>([]);
  const [pendingProject, setPendingProject] = useState<PendingProjectMcp[]>([]);
  const [approveTarget, setApproveTarget] = useState<PendingProjectMcp | null>(null);
  const [pendingConsent, setPendingConsent] = useState<{ server: McpServer; action: 'grant' | 'revoke' } | null>(null);
  const autoPromptedConsent = useRef<Set<string>>(new Set());
  const [snapshotOwner,setSnapshotOwner]=useState<PluginWorkspaceToken|null>(null);
  const snapshotCurrent=snapshotOwner!==null&&isCurrentScope(snapshotOwner);
  const servers=snapshotCurrent?storedServers:[];
  const runtimeSnapshot=snapshotCurrent?storedRuntimeSnapshot:null;
  useEffect(()=>{workspaceScope.current.mount();const stop=useConfigStore.subscribe(state=>workspaceScope.current.sync(state.config?.working_directory??''));return()=>{stop();workspaceScope.current.unmount();};},[]);


  const readSnapshot = async (manual=false) => {
    if(operation.current)return;
    const pending=snapshotRead.current;
    if(pending&&isCurrentScope(pending.scope)){
      if(manual){pending.manual=true;setRefreshing(true);}
      return pending.promise;
    }
    const scope=workspaceScope.current.capture();
    // Config not loaded yet (store starts with an empty working directory): skip instead of sending ''.
    if(!scope.workspace)return;
    const epoch=generation.current,sequence=++requestSequence.current;
    const read={scope,manual,promise:Promise.resolve()};snapshotRead.current=read;
    const current=()=>snapshotRead.current===read&&epoch===generation.current&&sequence===requestSequence.current&&isCurrentScope(scope);
    setLoading(!manual&&(!snapshotOwner||!isCurrentScope(snapshotOwner)));setRefreshing(manual);setError(null);
    read.promise=(async()=>{
      try{
        const {status,snapshot,workspace:responseWorkspace,consents:nextConsents=[],pendingProject:nextPending=[]}=await readMcpManagementSnapshot(effectiveSettingsWorkspace() || scope.workspace);
        setPendingProject(nextPending);
        if(!current())return;
        hasSnapshot.current=true;setSnapshotOwner(scope);setServers(status);setSnapshotWorkspace(responseWorkspace);setRuntimeSnapshot(snapshot);setConsents(nextConsents);setContextError(null);
        if(read.manual)addToast({type:'success',message:t('mcp.refreshSuccess')});
      }catch(error){
        if(!current())return;
        const message=formatInvokeError(error);setError(message);noteContextError(message);
        if(read.manual)toastErrorOnce(message,{type:'error',message:t('mcp.refreshFailed',{error:message})});
      }finally{
        if(snapshotRead.current===read){snapshotRead.current=null;if(isCurrentScope(workspaceScope.current.capture())){setLoading(false);setRefreshing(false);}}
      }
    })();
    return read.promise;
  };
  const loadServers=()=>readSnapshot(false);

  useEffect(() => {
    ++generation.current;snapshotRead.current=null; operation.current=false;operationRequest.current=null;hasSnapshot.current=false;setSnapshotOwner(null);
    setServers([]); setConsents([]); setSnapshotWorkspace(undefined); setRuntimeSnapshot(null); setOperatingServer(null); setRefreshing(false);
    setPendingConsent(null); autoPromptedConsent.current.clear();
    void loadServers();
    const changed = () => { void loadServers(); };
    window.addEventListener('poem-plugin-catalog-changed', changed);
    // Lifecycle can also change through an Agent/tool, outside this panel.
    // 面板不可见、窗口隐藏或正在流式查询时跳过轮询：每次快照都要扫描插件目录。
    const timer = window.setInterval(() => {
      if (document.visibilityState === 'hidden' || useMessageStore.getState().isQuerying) return;
      if (rootRef.current && rootRef.current.offsetParent === null) return;
      changed();
    }, 10000);
    return () => { ++generation.current; window.clearInterval(timer); window.removeEventListener('poem-plugin-catalog-changed', changed); };
  }, [workspace]);

  const handleRefresh=()=>readSnapshot(true);

  const handleToggle = async (server: McpServer) => {
    const scope=workspaceScope.current.capture();
    const requestId=crypto.randomUUID();
    const epoch = generation.current;
    const current = () => epoch === generation.current&&isCurrentScope(scope)&&operationRequest.current===requestId;

    if(operation.current||!snapshotOwner||!isCurrentScope(snapshotOwner))return;
    operation.current=true;operationRequest.current=requestId;++requestSequence.current;snapshotRead.current=null;
    setLoading(false);setRefreshing(false);
    setOperatingServer(server.id);
    let committed=false;
    try {
      await invoke('toggle_mcp_server', { serverId: server.id, expectedWorkspace:snapshotWorkspace??(effectiveSettingsWorkspace()||workspace||'') });
      committed=true;if(!current())return;
      const {status, snapshot, workspace:responseWorkspace, consents:nextConsents=[], pendingProject:nextPending=[]} = await readMcpManagementSnapshot(workspace??'');
      setPendingProject(nextPending);
      if (!current()) return;
      setSnapshotOwner(scope);setServers(status);setSnapshotWorkspace(responseWorkspace);
      setRuntimeSnapshot(snapshot);setConsents(nextConsents);
      addToast({
        type: 'info',
        message: t('mcp.toggleSuccess', {
          name: server.name,
          state: server.status === 'disabled' ? t('common.enabled') : t('common.disabled'),
        })
      });
    } catch (error) {
      if (!current()) return;
      const message = formatInvokeError(error);
      noteContextError(message);
      toastErrorOnce(message, { type: committed?'info':'error', message: t(committed?'plugins.marketplace.committedRefreshFailed':'mcp.operationFailed', { error: message }) });
    } finally {if(operationRequest.current===requestId){operationRequest.current=null;operation.current=false;if(isCurrentScope(workspaceScope.current.capture()))setOperatingServer(null);}window.dispatchEvent(new Event('poem-plugin-catalog-changed'));}
  };

  const handleRuntimeAction = async (
    server: McpServer,
    action: 'connect' | 'disconnect' | 'reconnect',
  ) => {
    const scope=workspaceScope.current.capture();
    const requestId=crypto.randomUUID();
    const epoch = generation.current;
    const current = () => epoch === generation.current&&isCurrentScope(scope)&&operationRequest.current===requestId;
    if(operation.current||!snapshotOwner||!isCurrentScope(snapshotOwner))return;
    operation.current=true;operationRequest.current=requestId;++requestSequence.current;snapshotRead.current=null;
    setLoading(false);setRefreshing(false);
    setOperatingServer(server.id);
    setError(null);
    let committed=false;
    try {
      const command = action === 'connect'
        ? 'connect_mcp_server'
        : action === 'disconnect'
          ? 'disconnect_mcp_server'
          : 'reconnect_mcp_server';
      await invoke(command, { serverId: server.id, expectedWorkspace:snapshotWorkspace??(effectiveSettingsWorkspace()||workspace||'') });
      committed=true;if(!current())return;
      const {status, snapshot, workspace:responseWorkspace, consents:nextConsents=[], pendingProject:nextPending=[]} = await readMcpManagementSnapshot(workspace??'');
      setPendingProject(nextPending);
      if (!current()) return;
      setSnapshotOwner(scope);setServers(status);setSnapshotWorkspace(responseWorkspace);
      setRuntimeSnapshot(snapshot);setConsents(nextConsents);
      addToast({ type: 'success', message: t('gui.mcpActionSucceeded', { name: server.name, action }) });
    } catch (runtimeError) {
      if (!current()) return;
      const message = formatInvokeError(runtimeError);
      setError(message);
      noteContextError(message);
      toastErrorOnce(message, { type: committed?'info':'error', message: t(committed?'plugins.marketplace.committedRefreshFailed':'mcp.operationFailed', { error: message }) });
    } finally {
      if(operationRequest.current===requestId){operationRequest.current=null;operation.current=false;if(isCurrentScope(workspaceScope.current.capture()))setOperatingServer(null);}
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
    }
  };

  // Authorization changes go through the backend with only the server name; the
  // backend rebuilds the command line from the current configuration itself.
  const runConsentAction = async (server: McpServer, action: 'grant' | 'revoke') => {
    const scope = workspaceScope.current.capture();
    const requestId = crypto.randomUUID();
    const epoch = generation.current;
    const current = () => epoch === generation.current && isCurrentScope(scope) && operationRequest.current === requestId;
    if (operation.current || !snapshotOwner || !isCurrentScope(snapshotOwner)) return;
    operation.current = true; operationRequest.current = requestId; ++requestSequence.current; snapshotRead.current = null;
    setLoading(false); setRefreshing(false);
    setOperatingServer(server.id);
    setError(null);
    try {
      const command = action === 'grant' ? 'grant_mcp_consent' : 'revoke_mcp_consent';
      const response = await invoke<McpManagementSnapshot>(command, { serverName: server.id });
      if (!current()) return;
      setSnapshotOwner(scope);
      setServers(response.status);
      setSnapshotWorkspace(response.workspace);
      setRuntimeSnapshot(response.snapshot);
      setConsents(response.consents ?? []);
      addToast({
        type: 'success',
        message: action === 'grant'
          ? t('mcp.consent.grantSuccess', { name: server.name })
          : t('mcp.consent.revokeSuccess', { name: server.name }),
      });
    } catch (consentError) {
      if (!current()) return;
      const message = formatInvokeError(consentError);
      addToast({
        type: 'error',
        message: action === 'grant'
          ? t('mcp.consent.grantFailed', { name: server.name, error: message })
          : t('mcp.consent.revokeFailed', { name: server.name, error: message }),
      });
    } finally {
      if (operationRequest.current === requestId) {
        operationRequest.current = null; operation.current = false;
        if (isCurrentScope(workspaceScope.current.capture())) setOperatingServer(null);
      }
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
    }
  };

  const consentFor = (name: string) => consents.find(item => item.name === name);

  // 深链接（聊天里的“授权…”链接、/mcp grant <name>）：快照就绪后直接弹出确认框。
  // 仍需用户在对话框中亲自确认，不会代为批准。
  const deepLink = useUIStore(state => state.pendingMcpConsent);
  useEffect(() => {
    if (!deepLink || !snapshotCurrent) return;
    useUIStore.getState().clearPendingMcpConsent();
    if (deepLink.action === 'approve') {
      // 项目级 .mcp.json 服务器的批准：同样只弹出确认框，由用户亲自确认。
      const pending = pendingProject.find(item => item.name === deepLink.name);
      if (pending) setApproveTarget(pending);
      else addToast({ type: 'info', message: t('mcp.project.notPending', { name: deepLink.name }) });
      return;
    }
    const server = servers.find(item => item.id === deepLink.name || item.name === deepLink.name);
    if (!server) {
      addToast({ type: 'error', message: t('mcp.consent.serverNotFound', { name: deepLink.name }) });
      return;
    }
    const consent = consentFor(server.id);
    if (deepLink.action === 'grant' && consent?.consent === 'not_required') {
      addToast({ type: 'info', message: t('mcp.consent.notRequired', { name: server.name }) });
      return;
    }
    if (deepLink.action === 'grant' && consent?.consent !== 'needs_consent') {
      addToast({ type: 'info', message: t('mcp.consent.alreadyGranted', { name: server.name }) });
      return;
    }
    setPendingConsent({ server, action: deepLink.action });
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [deepLink, snapshotCurrent, servers, consents]);

  // Approving a .mcp.json server sends only its name; the backend re-reads the definition itself.
  const runApproveProject = async (target: PendingProjectMcp) => {
    if (operation.current) return;
    const scope = workspaceScope.current.capture();
    operation.current = true;
    setOperatingServer(target.name);
    setError(null);
    try {
      const response = await invoke<McpManagementSnapshot>('approve_project_mcp_server', { serverName: target.name });
      if (!isCurrentScope(scope)) return;
      setSnapshotOwner(scope);
      setServers(response.status);
      setSnapshotWorkspace(response.workspace);
      setRuntimeSnapshot(response.snapshot);
      setConsents(response.consents ?? []);
      setPendingProject(response.pendingProject ?? []);
      addToast({ type: 'success', message: t('mcp.project.approveSuccess', { name: target.name }) });
    } catch (approveError) {
      if (!isCurrentScope(scope)) return;
      addToast({ type: 'error', message: t('mcp.project.approveFailed', { name: target.name, error: formatInvokeError(approveError) }) });
    } finally {
      operation.current = false;
      if (isCurrentScope(workspaceScope.current.capture())) setOperatingServer(null);
    }
  };

  // Ask at the point the runtime actually blocks an outside-sandbox stdio server.
  // Remember cancellations until the blocked state clears to avoid reopening every poll.
  useEffect(() => {
    const blockedNames = new Set(consents.filter(item => item.connection_blocked).map(item => item.name));
    for (const name of autoPromptedConsent.current) {
      if (!blockedNames.has(name)) autoPromptedConsent.current.delete(name);
    }
    if (pendingConsent) return;
    for (const item of consents) {
      if (item.connection_blocked && item.consent === 'needs_consent' && !autoPromptedConsent.current.has(item.name)) {
        const server = servers.find(candidate => candidate.id === item.name);
        if (server) {
          autoPromptedConsent.current.add(item.name);
          setPendingConsent({ server, action: 'grant' });
          break;
        }
      }
    }
  }, [consents, servers, pendingConsent]);

  const getStatusColor = (status: string) => {
    switch (status) {
      case 'available':
      case 'connected':
        return 'var(--color-success)';
      case 'connection_error':
      case 'authentication_error':
      case 'error':
      case 'invalid':
      case 'isolated':
        return 'var(--color-danger)';
      default: return 'var(--color-text-secondary)';
    }
  };

  const getStatusLabel = (status: string) => {
    const labels: Record<string, string> = {
      available: t('mcp.status.available'),
      configured: t('mcp.status.configured'),
      on_demand: t('plugins.settings.state.on_demand'),
      connected: t('mcp.state.connected'),
      connection_error: t('common.failed'),
      retry_backoff: t('mcp.state.retryBackoff'),
      isolated: t('mcp.state.isolated'),
      retry_ready: t('mcp.state.retryReady'),
      supervisor_unavailable: t('mcp.state.supervisorUnavailable'),
      disconnected: t('mcp.state.disconnected'),
      auth_required: t('mcp.state.authRequired'),
      authentication_error: t('mcp.state.authFailed'),
      authentication_unsupported: t('mcp.state.authUnsupported'),
      policy_blocked: t('mcp.state.policyBlocked'),
      invalid: t('mcp.state.invalid'),
      unsupported: t('mcp.state.unsupported'),
      snapshot: t('mcp.state.snapshot'),
      disabled: t('common.disabled'),
      unavailable: t('mcp.status.unavailable'),
      error: t('common.failed'),
    };
    return labels[status] ?? t('mcp.state.unknown');
  };

  const getTypeLabel = (type: string) => {
    const labels: Record<string, string> = {
      builtin: t('mcp.type.builtin'),
      stdio: t('mcp.type.stdio'),
      sse: t('mcp.type.sse'),
      http: t('mcp.type.http'),
      websocket: t('mcp.type.websocket'),
    };
    return labels[type] ?? type;
  };

  if (loading) {
    return (
      <div className="flex items-center justify-center py-12">
        <Loader2 className="w-6 h-6 animate-spin" style={{ color: 'var(--color-accent)' }} />
        <span className="ml-2" style={{ color: 'var(--color-text-secondary)' }}>{t('common.loading')}</span>
      </div>
    );
  }

  return (
    <div ref={rootRef} className="space-y-4">
      <div className="flex items-center justify-between">
        <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('mcp.title')}<SettingsHelpIcon helpId="McpConnectionsPanel:section0" /></h3>
        <SettingsFieldHelp helpId="McpConnectionsPanel:action0" choice><button
          onClick={handleRefresh}
          disabled={refreshing||operatingServer!==null}
          className="p-2 rounded-lg transition-all"
          style={{ color: 'var(--color-text-secondary)' }}
        >
          <RefreshCw className={`w-4 h-4 ${refreshing ? 'animate-spin' : ''}`} />
        </button></SettingsFieldHelp>
      </div>

      {error && (
        <div className="rounded-lg p-3 text-xs" style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)', color: 'var(--color-danger)' }}>
          {error}
        </div>
      )}

      {contextError && (
        <div className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
          {t('mcp.workspaceContextHint', { workspace: workspace || t('mcp.workspaceEmpty'), error: contextError })}
        </div>
      )}

      <div className="space-y-2">
        {runtimeSnapshot && (
          <div className="flex items-center gap-3 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            <span>Connected servers: {runtimeSnapshot.connected_count}</span>
            <span>Owned connections: {runtimeSnapshot.owned_connection_count ?? runtimeSnapshot.connected_count}</span>
            <span>Tool cache entries: {runtimeSnapshot.tool_cache_entries}</span>
            <span>Cached tools: {runtimeSnapshot.cached_tool_count}</span>
          </div>
        )}
        {!!runtimeSnapshot?.instances?.length && (
          <details className="rounded-lg border p-3 text-xs">
            <summary>{t('plugins.mcp.instances')}</summary>
            {runtimeSnapshot.instances.map(instance => (
              <div key={instance.instance_id} className="mt-2 break-all">
                <div>{instance.server_name} · {instance.state}</div>
                <div>{t('plugins.mcp.owner')}: {instance.owner_id} · generation {instance.generation}</div>
                {instance.error && <div role="alert" style={{ color: 'var(--color-danger)' }}>{instance.error}</div>}
              </div>
            ))}
          </details>
        )}
        {runtimeSnapshot?.plugin_failures?.map((failure, index) => (
          <div key={`${failure.plugin_id}:${failure.stage}:${failure.path}:${index}`} role="alert" className="rounded-lg p-3 text-xs break-all" style={{ color: 'var(--color-danger)' }}>
            {failure.plugin_id} [{failure.stage}] {failure.path}: {failure.error}
          </div>
        ))}
        {pendingProject.length > 0 && (
          <div className="rounded-lg p-3 text-xs space-y-2" style={{ border: '1px solid var(--color-border)' }}>
            <div className="flex items-center gap-1 font-medium" style={{ color: 'var(--color-danger)' }}>
              <ShieldAlert className="w-3 h-3" />
              {t('mcp.project.pendingTitle')}
            </div>
            <p style={{ color: 'var(--color-text-secondary)' }}>{t('mcp.project.pendingHint')}</p>
            {pendingProject.map(item => (
              <div key={item.name} className="flex flex-wrap items-center gap-2 break-all">
                <span className="font-medium">{item.name}</span>
                <span style={{ color: 'var(--color-text-secondary)' }}>[{item.transport}] {item.summary}</span>
                <button className="underline" disabled={operatingServer !== null} onClick={() => setApproveTarget(item)}>
                  {t('mcp.project.approveButton')}
                </button>
              </div>
            ))}
          </div>
        )}
        {servers.length === 0 && !error && (
          <div className="text-center py-8 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
            {t('mcp.description')}
          </div>
        )}
        {servers.map(server => {
          const runtime = runtimeSnapshot?.servers.find(item => item.name === server.id);
          return (
          <div
            key={server.id}
            className="flex items-center justify-between p-3 rounded-lg"
            style={{ backgroundColor: 'var(--color-bg-main)' }}
          >
            <div style={{ minWidth: 0 }}>
              <div className="font-medium text-sm" style={{ color: 'var(--color-text-primary)' }}>
                {server.name}
              </div>
              <div className="flex items-center gap-2 text-xs mt-0.5">
                <span style={{ color: 'var(--color-text-secondary)' }}>{getTypeLabel(server.type)}</span>
                <span style={{ color: getStatusColor(server.status) }}>• {getStatusLabel(server.status)}</span>
              </div>
              {runtime?.supervisor && (
                <div role="status" className="text-xs mt-2 rounded p-2" style={{ color: 'var(--color-danger)', backgroundColor: 'rgba(239,68,68,0.08)' }}>
                  {runtime.supervisor.state === 'supervisor_unavailable' ? t('mcp.state.supervisorUnavailableHelp') : runtime.supervisor.state === 'isolated' ? t('mcp.state.isolatedHelp') : runtime.supervisor.state === 'retry_backoff' ? t('mcp.state.backoffHelp',{seconds:Math.ceil(runtime.supervisor.retryAfterMs / 1000)}) : t('mcp.state.retryReadyHelp')}
                  <span className="ml-2">{t('mcp.state.failureCount',{count:runtime.supervisor.consecutiveFailures,budget:runtime.supervisor.failureBudget})}</span>
                  <button className="ml-3 underline" disabled={operatingServer !== null || server.disabled} onClick={() => handleRuntimeAction(server, 'reconnect')}>{t('mcp.state.retryManually')}</button>
                  <div className="mt-1" style={{ color: 'var(--color-text-secondary)' }}>{t('mcp.state.noAutomaticReplay')}</div>
                </div>
              )}
              {(() => {
                const consent = consentFor(server.id);
                if (!consent || consent.consent === 'not_required') return null;
                const needs = consent.consent === 'needs_consent';
                return (
                  <div className="flex flex-wrap items-center gap-2 text-xs mt-1">
                    <span
                      className="inline-flex items-center gap-1 rounded px-2 py-0.5"
                      style={{
                        color: needs ? 'var(--color-danger)' : 'var(--color-success)',
                        backgroundColor: needs ? 'rgba(239,68,68,0.08)' : 'rgba(16,185,129,0.08)',
                      }}
                    >
                      {needs ? <ShieldAlert className="w-3 h-3" /> : <ShieldCheck className="w-3 h-3" />}
                      {needs ? t('mcp.consent.needsBadge') : t('mcp.consent.grantedBadge')}
                    </span>
                    {needs ? (
                      <button
                        className="underline"
                        disabled={operatingServer !== null}
                        onClick={() => setPendingConsent({ server, action: 'grant' })}
                      >
                        {t('mcp.consent.grantButton')}
                      </button>
                    ) : (
                      <button
                        className="underline"
                        disabled={operatingServer !== null}
                        onClick={() => setPendingConsent({ server, action: 'revoke' })}
                      >
                        {t('mcp.consent.revokeButton')}
                      </button>
                    )}
                    {consent.connection_blocked && (
                      <span role="alert" style={{ color: 'var(--color-danger)' }}>{t('mcp.consent.blockedHint')}</span>
                    )}
                  </div>
                );
              })()}
              {server.detail && (
                <div className="text-xs mt-1" style={{ color: 'var(--color-text-secondary)', wordBreak: 'break-word' }}>
                  {server.detail}
                </div>
              )}
              {(server.tool_count !== undefined || server.resource_count !== undefined) && (
                <div className="flex items-center gap-3 text-xs mt-1" style={{ color: 'var(--color-text-secondary)' }}>
                  <span>{t('mcp.toolsCount', { count: server.tool_count ?? 0 })}</span>
                  <span>{t('mcp.resourcesCount', { count: server.resource_count ?? 0 })}</span>
                  {runtime && <span>Prompts: {runtime.prompt_count}</span>}
                  {runtime && <span>Generation: {runtime.generation}</span>}
                </div>
              )}
              {server.source_path && (
                <div className="text-xs mt-1" title={server.source_path} style={{ color: 'var(--color-text-tertiary)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: '560px' }}>
                  {server.source_path}
                </div>
              )}
            </div>
            <div className="flex items-center gap-1">
              {true && (
                <SettingsFieldHelp helpId="McpConnectionsPanel:action1" choice><button
                  onClick={() => handleRuntimeAction(
                    server,
                    server.status === 'connected' ? 'disconnect' : 'connect',
                  )}
                  disabled={operatingServer !== null||(server.status!=='connected'&&(server.disabled||server.status==='disabled'))}
                  className="p-2 rounded-lg transition-all"
                  style={{ color: server.status === 'connected' ? 'var(--color-danger)' : 'var(--color-accent)' }}
                  title={server.status === 'connected' ? t('mcp.quickDisconnect') : server.disabled||server.status==='disabled' ? t('mcp.state.enableBeforeConnect') : t('mcp.quickStart')}
                >
                  {operatingServer === server.id
                    ? <Loader2 className="w-4 h-4 animate-spin" />
                    : server.status === 'connected'
                      ? <Unplug className="w-4 h-4" />
                      : <PlugZap className="w-4 h-4" />}
                </button></SettingsFieldHelp>
              )}
              {server.status === 'connected' && (
                <SettingsFieldHelp helpId="McpConnectionsPanel:action2" choice><button
                  onClick={() => handleRuntimeAction(server, 'reconnect')}
                  disabled={operatingServer !== null}
                  className="p-2 rounded-lg transition-all"
                  style={{ color: 'var(--color-accent)' }}
                  title={t('mcp.quickReconnect')}
                >
                  <RefreshCw className="w-4 h-4" />
                </button></SettingsFieldHelp>
              )}
              <SettingsFieldHelp helpId="McpConnectionsPanel:toggle0" choice><button
                onClick={() => handleToggle(server)}
                disabled={!server.source_path || operatingServer !== null}
                className="p-2 rounded-lg transition-all"
                style={{
                  backgroundColor: server.status !== 'disabled' ? 'rgba(16, 185, 129, 0.1)' : 'var(--color-bg-canvas)',
                  color: server.status !== 'disabled' ? 'var(--color-success)' : 'var(--color-text-secondary)',
                  opacity: server.source_path ? 1 : 0.45,
                }}
                title={server.source_path ? t('mcp.toggleConfigured') : t('mcp.builtinNotToggleable')}
              >
                <Power className="w-4 h-4" />
              </button></SettingsFieldHelp>
            </div>
          </div>
          );
        })}
      </div>

      <McpSupervisorMaintenance />
      <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
        {t('mcp.description')}
      </p>
      {approveTarget && (
        <ConfirmDialog
          title={t('mcp.project.dialogTitle', { name: approveTarget.name })}
          message={t('mcp.project.dialogRisk')}
          details={
            <div className="mb-6 space-y-2 text-xs break-all" style={{ color: 'var(--color-text-secondary)' }}>
              <p>{t('mcp.consent.dialogServer', { name: approveTarget.name })}</p>
              <p>{t('mcp.project.dialogTarget', { transport: approveTarget.transport, target: approveTarget.summary })}</p>
              <p>{t('mcp.project.dialogScope')}</p>
            </div>
          }
          confirmText={t('mcp.project.dialogConfirm')}
          danger
          loading={operatingServer !== null}
          onConfirm={() => { const target = approveTarget; setApproveTarget(null); void runApproveProject(target); }}
          onCancel={() => setApproveTarget(null)}
        />
      )}
      {pendingConsent && (() => {
        const { server, action } = pendingConsent;
        const consent = consentFor(server.id);
        const envKeys = consent?.env_keys ?? [];
        const commandLine = consent?.command_line ?? server.command ?? '';
        const envText = envKeys.length > 0 ? envKeys.join(', ') : t('mcp.consent.envNone');
        const close = () => setPendingConsent(null);
        if (action === 'revoke') {
          return (
            <ConfirmDialog
              title={t('mcp.consent.revokeConfirmTitle', { name: server.name })}
              message={t('mcp.consent.revokeConfirmMessage')}
              confirmText={t('mcp.consent.revokeConfirm')}
              danger
              loading={operatingServer !== null}
              onConfirm={() => { close(); void runConsentAction(server, 'revoke'); }}
              onCancel={close}
            />
          );
        }
        return (
          <ConfirmDialog
            title={t('mcp.consent.dialogTitle', { name: server.name })}
            message={t('mcp.consent.dialogRisk')}
            details={
              <div className="mb-6 space-y-2 text-xs break-all" style={{ color: 'var(--color-text-secondary)' }}>
                <p>{t('mcp.consent.dialogServer', { name: server.name })}</p>
                <p>{t('mcp.consent.dialogCommand', { command: commandLine })}</p>
                <p>{t('mcp.consent.dialogEnv', { env: envText })}</p>
                <p>{t('mcp.consent.dialogBoundary')}</p>
                <p>{t('mcp.consent.dialogScope')}</p>
                <p>{t('mcp.consent.dialogRevoke')}</p>
              </div>
            }
            confirmText={t('mcp.consent.dialogConfirm')}
            danger
            loading={operatingServer !== null}
            onConfirm={() => { close(); void runConsentAction(server, 'grant'); }}
            onCancel={close}
          />
        );
      })()}
    </div>
  );
}
