import { currentLocale } from '../../i18n';
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { usePanelStore } from '../../stores/usePanelStore';
import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { CheckCircle, Database, FileText, FolderInput, FolderTree, Loader2, RefreshCw, Undo2, Wrench, XCircle } from 'lucide-react';
import { useUIStore } from '../../stores/useUIStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';

interface PoemaiSessionSummary {
  id: string;
  path: string;
  transcript_path?: string;
  transcript_bytes: number;
  tasks_count: number;
  tool_results_count: number;
  modified_at?: number;
}

interface QuarantinedSession {
  sessionId: string;
  backupName: string;
}

interface PoemaiCacheSummary {
  root_path: string;
  exists: boolean;
  poem_root_path: string;
  poem_exists: boolean;
  session_count: number;
  total_transcript_bytes: number;
  total_task_count: number;
  total_tool_result_count: number;
  poem_entries: PoemDirectoryEntry[];
  sessions: PoemaiSessionSummary[];
}

interface PoemDirectoryEntry {
  name: string;
  path: string;
  exists: boolean;
  is_dir: boolean;
  file_count: number;
  total_bytes: number;
  writable: boolean;
  purpose: string;
  children: PoemDirectoryEntry[];
}

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function formatTime(value: number | undefined, fallback: string) {
  if (!value) return fallback;
  return new Date(value).toLocaleString(currentLocale());
}

export function CacheSettings() {
  const { addToast } = useUIStore();
  const { loadSessions } = useSessionStore();
  const { t } = useI18n();
  const [summary, setSummary] = useState<PoemaiCacheSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [importingId, setImportingId] = useState<string | null>(null);
  const [quarantined, setQuarantined] = useState<QuarantinedSession[]>([]);
  const [restoringName, setRestoringName] = useState<string | null>(null);

  const loadSummary = async () => {
    setLoading(true);
    try {
      const data = await invoke<PoemaiCacheSummary>('inspect_poemai_cache');
      setSummary(data);
      setQuarantined(await invoke<QuarantinedSession[]>('list_quarantined_sessions').catch(() => []));
    } catch (error) {
      addToast({ type: 'error', message: t('cache.loadFailed', { error: formatInvokeError(error) }) });
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    loadSummary();
  }, []);

  const importSession = async (sessionId: string) => {
    setImportingId(sessionId);
    try {
      await invoke('import_poemai_session', { sessionId });
      await loadSessions();
      await usePanelStore.getState().openSession(sessionId);
      addToast({ type: 'success', message: t('cache.importSuccess') });
    } catch (error) {
      addToast({ type: 'error', message: t('cache.importFailed', { error: formatInvokeError(error) }) });
    } finally {
      setImportingId(null);
    }
  };

  const restoreSession = async (backupName: string) => {
    setRestoringName(backupName);
    try {
      await invoke('restore_quarantined_session', { backupName });
      await loadSessions();
      await loadSummary();
      addToast({ type: 'success', message: t('cache.restoreSuccess') });
    } catch (error) {
      addToast({ type: 'error', message: t('cache.restoreFailed', { error: formatInvokeError(error) }) });
    } finally {
      setRestoringName(null);
    }
  };

  if (loading) {
    return (
      <div className="flex items-center justify-center py-12">
        <Loader2 className="w-6 h-6 animate-spin" style={{ color: 'var(--color-accent)' }} />
        <span className="ml-2" style={{ color: 'var(--color-text-secondary)' }}>{t('common.loading')}</span>
      </div>
    );
  }

  if (!summary) {
    return <div style={{ color: 'var(--color-text-secondary)' }}>{t('cache.empty')}</div>;
  }

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('cache.title')}<SettingsHelpIcon helpId="CacheSettings:section0" /></h3>
          <div className="text-xs mt-1" title={summary.root_path} style={{ color: 'var(--color-text-secondary)', wordBreak: 'break-word' }}>
            .poemai: {summary.root_path}
          </div>
          <div className="text-xs mt-1" title={summary.poem_root_path} style={{ color: 'var(--color-text-secondary)', wordBreak: 'break-word' }}>
            .poem: {summary.poem_root_path}
          </div>
        </div>
        <SettingsFieldHelp helpId="CacheSettings:action0" choice><button
          onClick={loadSummary}
          className="p-2 rounded-lg transition-all"
          style={{ color: 'var(--color-text-secondary)' }}
        >
          <RefreshCw className="w-4 h-4" />
        </button></SettingsFieldHelp>
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="flex items-center gap-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {summary.poem_exists ? <CheckCircle className="w-4 h-4" /> : <XCircle className="w-4 h-4" />}
            {t('cache.poemProjectDirectory')}<SettingsHelpIcon helpId="CacheSettings:project" />
          </div>
          <div className="text-lg font-semibold mt-2" style={{ color: 'var(--color-text-primary)' }}>
            {summary.poem_exists ? t('common.exists') : t('common.notCreated')}
          </div>
        </div>
        <div className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="flex items-center gap-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {summary.exists ? <CheckCircle className="w-4 h-4" /> : <XCircle className="w-4 h-4" />}
            {t('cache.poemaiWorkspaceCache')}<SettingsHelpIcon helpId="CacheSettings:workspace" />
          </div>
          <div className="text-lg font-semibold mt-2" style={{ color: 'var(--color-text-primary)' }}>
            {summary.exists ? t('common.exists') : t('common.notCreated')}
          </div>
        </div>
      </div>

      <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
        {[
          { icon: <Database className="w-4 h-4" />, label: t('cache.sessions'), value: summary.session_count },
          { icon: <FileText className="w-4 h-4" />, label: t('cache.transcript'), value: formatBytes(summary.total_transcript_bytes) },
          { icon: <Wrench className="w-4 h-4" />, label: t('cache.tasks'), value: summary.total_task_count },
          { icon: <Wrench className="w-4 h-4" />, label: t('cache.toolResults'), value: summary.total_tool_result_count },
        ].map(item => (
          <div key={item.label} className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div className="flex items-center gap-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {item.icon}
              {item.label}
            </div>
            <div className="text-lg font-semibold mt-2" style={{ color: 'var(--color-text-primary)' }}>{item.value}</div>
          </div>
        ))}
      </div>

      {!summary.exists && (
        <div className="p-3 rounded-lg text-sm" style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>
          {t('cache.notCreatedHint')}
        </div>
      )}

      <div className="space-y-2">
        <div className="flex items-center gap-2">
          <FolderTree className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
          <h4 className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{t('cache.poemDiagnostics')}<SettingsHelpIcon helpId="CacheSettings:section1" /></h4>
        </div>
        {summary.poem_entries.map(entry => (
          <div key={entry.name} className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div className="flex items-start justify-between gap-3">
              <div style={{ minWidth: 0 }}>
                <div className="flex items-center gap-2">
                  {entry.exists ? (
                    <CheckCircle className="w-4 h-4" style={{ color: 'var(--color-success)' }} />
                  ) : (
                    <XCircle className="w-4 h-4" style={{ color: 'var(--color-text-tertiary)' }} />
                  )}
                  <span className="font-medium text-sm" style={{ color: 'var(--color-text-primary)' }}>{entry.name}</span><SettingsHelpIcon helpId="CacheSettings:entry" title={entry.name} description={entry.purpose} />
                </div>
                <div className="text-xs mt-1" style={{ color: 'var(--color-text-secondary)' }}>{entry.purpose}</div>
                <div className="text-xs mt-1 truncate" title={entry.path} style={{ color: 'var(--color-text-tertiary)', maxWidth: '720px' }}>
                  {entry.path}
                </div>
              </div>
              <div className="text-xs text-right shrink-0" style={{ color: 'var(--color-text-secondary)' }}>
                <div>{entry.file_count} {t('common.files')}</div>
                <div>{formatBytes(entry.total_bytes)}</div>
                <div>{entry.writable ? t('common.writable') : t('common.notWritable')}</div>
              </div>
            </div>
            {entry.children.length > 0 && (
              <div className="flex flex-wrap gap-2 mt-3">
                {entry.children.map(child => (
                  <span
                    key={child.path}
                    className="px-2 py-1 rounded text-xs"
                    title={child.path}
                    style={{ backgroundColor: 'var(--color-bg-secondary)', color: 'var(--color-text-secondary)' }}
                  >
                    {child.name} · {child.file_count} {t('common.files')}
                  </span>
                ))}
              </div>
            )}
          </div>
        ))}
      </div>

      <div className="space-y-2">
        <div className="flex items-center gap-2">
          <Database className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
          <h4 className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{t('cache.poemaiSessions')}<SettingsHelpIcon helpId="CacheSettings:section2" /></h4>
        </div>
        {summary.sessions.map(session => (
          <div key={session.id} className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div className="flex items-start justify-between gap-4">
              <div style={{ minWidth: 0 }}>
                <div className="font-medium text-sm" style={{ color: 'var(--color-text-primary)' }}>{session.id}</div>
                <div className="text-xs mt-1" title={session.path} style={{ color: 'var(--color-text-tertiary)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: '620px' }}>
                  {session.path}
                </div>
              </div>
              <div className="flex items-center gap-2">
                <div className="text-xs text-right" style={{ color: 'var(--color-text-secondary)' }}>{formatTime(session.modified_at, t('common.unknown'))}</div>
                <SettingsFieldHelp helpId="CacheSettings:action1" choice><button
                  onClick={() => importSession(session.id)}
                  disabled={!session.transcript_path || importingId === session.id}
                  className="p-2 rounded-lg transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                  title={t('cache.importOpen')}
                  style={{ color: 'var(--color-text-secondary)' }}
                >
                  {importingId === session.id ? (
                    <Loader2 className="w-4 h-4 animate-spin" />
                  ) : (
                    <FolderInput className="w-4 h-4" />
                  )}
                </button></SettingsFieldHelp>
              </div>
            </div>
            <div className="flex flex-wrap gap-3 text-xs mt-3" style={{ color: 'var(--color-text-secondary)' }}>
              <span>transcript {formatBytes(session.transcript_bytes)}</span>
              <span>{t('cache.tasks')} {session.tasks_count}</span>
              <span>{t('cache.toolResults')} {session.tool_results_count}</span>
            </div>
          </div>
        ))}
      </div>

      <div className="space-y-2">
        <h4 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('cache.quarantineTitle')}</h4>
        <div className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('cache.quarantineHint')}</div>
        {quarantined.length === 0 && <div className="text-xs" style={{ color: 'var(--color-text-tertiary)' }}>{t('cache.quarantineEmpty')}</div>}
        {quarantined.map(item => (
          <div key={item.backupName} className="flex items-center justify-between gap-4 p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div className="font-medium text-sm" title={item.backupName} style={{ color: 'var(--color-text-primary)', minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{item.sessionId}</div>
            <button
              type="button"
              onClick={() => restoreSession(item.backupName)}
              disabled={restoringName === item.backupName}
              className="flex items-center gap-1 px-2 py-1 rounded-lg text-xs transition-all disabled:opacity-50 disabled:cursor-not-allowed"
              style={{ color: 'var(--color-text-secondary)' }}
            >
              {restoringName === item.backupName ? <Loader2 className="w-4 h-4 animate-spin" /> : <Undo2 className="w-4 h-4" />}
              {t('cache.restore')}
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}
