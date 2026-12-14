import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useMemo, useState } from 'react';
import { ChevronDown, FileCode2, RotateCcw } from 'lucide-react';
import type { ToolResult } from '../../stores/useMessageStore';
import { useMessageStore } from '../../stores/useMessageStore';
import { useUIStore } from '../../stores/useUIStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { collectFileChanges, diffLines } from '../../utils/fileChanges';
import { cleanWorkspacePath } from '../../utils/path';

export function EditedFilesCard({ tools, messageId, readOnly, sessionId, streaming = false }: { tools: ToolResult[]; messageId: string; readOnly: boolean; sessionId?: string; streaming?: boolean }) {
  useLocaleRefresh();
  const [collapsed, setCollapsed] = useState(false);
  const openChanges = (path?: string) => {
    const owner = sessionId || useSessionStore.getState().currentSession?.id;
    if (owner) window.dispatchEvent(new CustomEvent('poemai:open-file-changes', { detail: { sessionId: owner, messageId, files, selectedPath: path } }));
  };
  const files = useMemo(() => collectFileChanges(tools).map(file => {
    const diff = diffLines(file.before, file.after);
    return { ...file, diff, added: diff.filter(line => line.kind === 'add').length, removed: diff.filter(line => line.kind === 'remove').length };
  }), [tools]);
  useEffect(() => {
    if (sessionId && files.length) window.dispatchEvent(new CustomEvent('poemai:update-file-changes', {
      detail: { sessionId, messageId, files },
    }));
  }, [sessionId, messageId, files]);
  const querying = useMessageStore(state => state.isQuerying);
  const undo = () => {
    const messages = useMessageStore.getState().messages;
    const index = messages.findIndex(message => message.id === messageId);
    const user = messages.slice(0, index).reverse().find(message => message.role === 'user');
    if (user) useUIStore.getState().openRewindDialogFor(user.id);
  };
  const canUndo = useMessageStore(state => {
    const index = state.messages.findIndex(message => message.id === messageId);
    return index > 0 && state.messages.slice(0, index).some(message => message.role === 'user');
  });
  if (!files.length) return null;
  if (streaming) return <button type="button" className="edited-files-capsule mt-3" onClick={() => openChanges()}
    aria-label={translateCurrent("ui.text.0a81d1246969", { p0: files.length })} title={translateCurrent("ui.text.b83a2a29ccb8")}>
    <span>{files.length}  {translateCurrent("ui.text.8f62c1402739")}</span><span className="file-change-counts"><span>+{files.reduce((n, file) => n + file.added, 0)}</span><span>-{files.reduce((n, file) => n + file.removed, 0)}</span></span>
  </button>;
  return <section className="edited-files-card mt-4" aria-label={translateCurrent("ui.text.f31c63865af1")}>
    <div className="edited-files-header">
      <span className="edited-files-icon"><FileCode2 size={22} /></span>
      <div className="min-w-0 flex-1"><strong>{translateCurrent("ui.text.d0c9d92453ab")} {files.length}  {translateCurrent("ui.text.2d4a2ac123bd")}</strong><div className="file-change-counts"><span>+{files.reduce((n, file) => n + file.added, 0)}</span><span>-{files.reduce((n, file) => n + file.removed, 0)}</span></div></div>
      {!readOnly && <button type="button" disabled={querying || !canUndo} onClick={undo} title={translateCurrent("ui.text.d053015c1b01")}>{translateCurrent("ui.text.a9b673c76b7b")} <RotateCcw size={14} /></button>}
      <button type="button" onClick={() => openChanges()}>{translateCurrent("ui.text.521c998cb8cf")}</button>
    </div>
    {!collapsed && <div>{files.map(file => <button type="button" key={file.path} data-file-path={file.path} className="edited-file-row" title={file.path} onClick={() => openChanges(file.path)}>
      <FileCode2 size={15} className="shrink-0 opacity-60" /><span className="edited-file-path min-w-0 flex-1 text-left" title={cleanWorkspacePath(file.path)}><span className="edited-file-directory">{cleanWorkspacePath(file.path).replace(/\\/g, '/').split('/').slice(0, -1).join('/')}/</span><span className="edited-file-name">{cleanWorkspacePath(file.path).replace(/\\/g, '/').split('/').pop()}</span></span><span className="file-change-counts"><span>+{file.added}</span><span>-{file.removed}</span></span>
    </button>)}

    </div>}
    <button type="button" className="edited-files-footer" aria-expanded={!collapsed} onClick={() => setCollapsed(!collapsed)}>{collapsed ? translateCurrent("ui.text.89f92139c2ca") : translateCurrent("ui.text.5aff278dfeb0")}<ChevronDown size={16} className={collapsed ? '' : 'rotate-180'} /></button>
  </section>;
}
