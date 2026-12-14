import { translateCurrent, useI18n as useLocaleRefresh } from '../../i18n';
import { useId, useMemo, useState } from 'react';
import { ChevronDown, Copy, ExternalLink, FileSearch, FolderOpen, ListCollapse, ListTree, PanelRightClose, SquareArrowOutUpRight } from 'lucide-react';
import { diffLines, displayFilePath, type FileChange } from '../../utils/fileChanges';
import { changedFileAction } from '../../services/fileActions';
import { useConfigStore } from '../../stores/useConfigStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { FileTypeIcon } from '../common/FileTypeIcon';
import { HighlightedDiff, type ReviewLine } from './HighlightedDiff';
import { ReviewMenu } from './ReviewMenu';
import './fileReview.css';

export interface FileChangesSelection { sessionId: string; messageId: string; files: FileChange[]; selectedPath?: string }
type ReviewRange = 'all' | 'latest';
const reviewVersion = (file: FileChange, range: ReviewRange) => range === 'latest' && file.revisions?.length ? file.revisions[file.revisions.length - 1] : file;

function FileReview({ file, range, full }: { file: FileChange; range: ReviewRange; full: boolean }) {
  const [revision, setRevision] = useState(-1);
  const [expandedContext, setExpandedContext] = useState(false);
  const [limit, setLimit] = useState(3000);
  const version = revision < 0 ? reviewVersion(file, range) : file.revisions?.[revision] || file;
  const lines = useMemo(() => {
    let oldLine = 0, newLine = 0;
    return diffLines(version.before, version.after).map((line, index): ReviewLine => ({ ...line, index, oldLine: line.kind === 'add' ? null : ++oldLine, newLine: line.kind === 'remove' ? null : ++newLine }));
  }, [version.before, version.after]);
  const showFull = full || expandedContext;
  const visible = useMemo(() => {
    if (showFull) return lines;
    const included = new Set<number>();
    lines.forEach((line, index) => { if (line.kind !== 'same') for (let nearby = Math.max(0, index - 3); nearby <= Math.min(lines.length - 1, index + 3); nearby++) included.add(nearby); });
    return lines.filter(line => included.has(line.index));
  }, [lines, showFull]);
  const shown = useMemo(() => visible.slice(0, limit), [visible, limit]);

  return <div className="review-file-diff">
    {(file.revisions?.length || 0) > 1 && <div className="review-revision-toolbar">
      <label className="review-select"><select aria-label={translateCurrent('ui.text.3b72114107aa', { p0: file.path })} value={revision}
        onChange={event => { setRevision(Number(event.target.value)); setLimit(3000); setExpandedContext(false); }}>
        <option value={-1}>{translateCurrent(range === 'all' ? 'ui.text.dc79fc6d8fcd' : 'changes.review.latest')}</option>
        {file.revisions?.map((step, index) => <option key={index} value={index}>{translateCurrent('ui.text.af50a0fe2a50')} {index + 1} · {step.toolName}</option>)}
      </select><ChevronDown size={12} aria-hidden="true" /></label>
    </div>}
    <HighlightedDiff path={file.path} before={version.before} after={version.after} lines={shown} onExpand={() => setExpandedContext(true)} />
    {!visible.length && <p className="review-empty">{translateCurrent('ui.text.4968b73d2ebe')}</p>}
    {!showFull && visible.length > 0 && visible[visible.length - 1].index < lines.length - 1 && <button type="button" onClick={() => setExpandedContext(true)} className="review-diff-gap">{translateCurrent('changes.review.hiddenLines', { count: lines.length - 1 - visible[visible.length - 1].index })}</button>}
    {visible.length > limit && <button type="button" onClick={() => setLimit(limit + 3000)} className="review-diff-gap">{translateCurrent('ui.text.d3ff00d1a62e')} {visible.length - limit} {translateCurrent('ui.text.39aac487d527')}</button>}
    {version.before.endsWith('\n') !== version.after.endsWith('\n') && <p className="review-newline-note">{translateCurrent('ui.text.c889f1c51b30')}{version.after.endsWith('\n') ? translateCurrent('ui.text.7a8a11ead507') : translateCurrent('ui.text.6135d4159e89')}</p>}
  </div>;
}

function ChangeCounts({ added, removed }: { added: number; removed: number }) {
  return <span className="review-counts"><span>+{added}</span><span>-{removed}</span></span>;
}

export function FileChangesWorkspace({ selection, onClose }: { selection: FileChangesSelection; onClose: () => void }) {
  useLocaleRefresh();
  const firstPath = selection.selectedPath || selection.files[0]?.path;
  const [selectedPath, setSelectedPath] = useState(firstPath);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set(selection.files.filter(file => file.path !== firstPath).map(file => file.path)));
  const [visited, setVisited] = useState(() => new Set([firstPath]));
  const [range, setRange] = useState<ReviewRange>('all');
  const [full, setFull] = useState(false);
  const panelId = useId();
  const sessionDirectory = useSessionStore(state => state.sessions.find(session => session.id === selection.sessionId)?.working_directory);
  const configuredDirectory = useConfigStore(state => state.config?.working_directory);
  const directory = displayFilePath(sessionDirectory || configuredDirectory || '').replace(/\/$/, '');
  const relativePath = (path: string) => {
    const normalized = displayFilePath(path);
    const caseInsensitive = /^[a-z]:\//i.test(normalized) || normalized.startsWith('//');
    const prefix = `${directory}/`;
    return directory && (caseInsensitive ? normalized.toLowerCase().startsWith(prefix.toLowerCase()) : normalized.startsWith(prefix)) ? normalized.slice(prefix.length) : normalized;
  };
  const files = useMemo(() => selection.files.map(file => {
    const version = reviewVersion(file, range);
    const lines = diffLines(version.before, version.after);
    return { ...file, added: lines.filter(line => line.kind === 'add').length, removed: lines.filter(line => line.kind === 'remove').length };
  }), [selection.files, range]);
  const activeFile = files.find(file => file.path === selectedPath) || files[0];
  const openFile = (file: FileChange) => window.dispatchEvent(new CustomEvent('poemai:open-resource', { detail: {
    sessionId: selection.sessionId, id: `${selection.sessionId}:file:${file.path}`, kind: 'file', target: file.path, title: displayFilePath(file.path).split('/').pop(),
  } }));
  const expandAll = () => { setVisited(new Set(files.map(file => file.path))); setCollapsed(new Set()); };

  return <aside className="file-review-workspace" aria-label={translateCurrent('ui.text.390dfe02319e')}>
    <header className="review-summary-toolbar">
      <div className="review-summary-pill">
        <label className="review-select"><select aria-label={translateCurrent('changes.review.range')} value={range} onChange={event => setRange(event.target.value as ReviewRange)}>
          <option value="all">{translateCurrent('changes.review.round')}</option><option value="latest">{translateCurrent('changes.review.latest')}</option>
        </select><ChevronDown size={13} aria-hidden="true" /></label>
        <ChangeCounts added={files.reduce((count, file) => count + file.added, 0)} removed={files.reduce((count, file) => count + file.removed, 0)} />
      </div>
      <div className="review-summary-actions">
        <div className="review-action-pill">
          <ReviewMenu label={translateCurrent('changes.review.actions')} items={[
            { label: translateCurrent('ui.text.695704a261cb'), icon: <ListTree size={16} />, onSelect: expandAll },
            { label: translateCurrent('ui.text.2fabdc5d8190'), icon: <ListCollapse size={16} />, onSelect: () => setCollapsed(new Set(files.map(file => file.path))) },
            { label: translateCurrent(full ? 'ui.text.033add2ef81e' : 'ui.text.0bdbe3f7a017'), icon: <FileSearch size={16} />, onSelect: () => setFull(!full) },
            { label: translateCurrent('ui.text.38e7ece9b292'), icon: <PanelRightClose size={16} />, onSelect: onClose },
          ]} />
          <button type="button" className="review-icon-button" disabled={!activeFile} title={translateCurrent('ui.text.3af7c9502b05')} aria-label={translateCurrent('ui.text.4c8a4e3da39e')} onClick={() => activeFile && openFile(activeFile)}><FileSearch size={18} /></button>
        </div>
        <button type="button" className="review-icon-button review-copy-pill" disabled={!activeFile} title={translateCurrent('ui.text.3e11925eb6cf')} aria-label={translateCurrent('ui.text.3e11925eb6cf')} onClick={() => activeFile && void changedFileAction(activeFile.path, 'copy')}><Copy size={18} /></button>
      </div>
    </header>
    <div className="review-files-scroll" aria-label={translateCurrent('ui.text.e8e1a8da825e')}>
      {files.map((file, index) => {
        const path = relativePath(file.path);
        const slash = path.lastIndexOf('/');
        const expanded = visited.has(file.path) && !collapsed.has(file.path);
        const contentId = `${panelId}-file-${index}`;
        return <section key={file.path} data-file-path={file.path} className="review-file-section" data-selected={selectedPath === file.path}>
          <div className="review-file-toolbar">
            <button type="button" className="review-file-toggle" title={displayFilePath(file.path)} aria-current={selectedPath === file.path ? 'true' : undefined} aria-expanded={expanded} aria-controls={contentId}
              onClick={() => { setSelectedPath(file.path); setVisited(current => new Set([...current, file.path])); setCollapsed(current => { const next = new Set(current); if (expanded) next.add(file.path); else next.delete(file.path); return next; }); }}>
              <span className="review-file-type"><FileTypeIcon path={file.path} size={20} /><ChevronDown size={15} className="review-file-chevron" data-expanded={expanded} /></span>
              <span className="review-file-path"><span className="review-file-directory">{slash >= 0 ? path.slice(0, slash + 1) : ''}</span><span className="review-file-name">{path.slice(slash + 1)}</span></span>
              <ChangeCounts added={file.added} removed={file.removed} />
            </button>
            <button type="button" className="review-icon-button" title={translateCurrent('ui.text.3af7c9502b05')} aria-label={translateCurrent('ui.text.4c8a4e3da39e')} onClick={() => openFile(file)}><SquareArrowOutUpRight size={16} /></button>
            <ReviewMenu label={translateCurrent('changes.review.fileActions', { path })} items={[
              { label: translateCurrent('ui.text.173c40f60c7b'), icon: <ExternalLink size={16} />, onSelect: () => void changedFileAction(file.path, 'vscode') },
              { label: translateCurrent('ui.text.59eb1eedf334'), icon: <FolderOpen size={16} />, onSelect: () => void changedFileAction(file.path, 'reveal') },
              { label: translateCurrent('ui.text.3e11925eb6cf'), icon: <Copy size={16} />, onSelect: () => void changedFileAction(file.path, 'copy') },
            ]} />
          </div>
          <div id={contentId} hidden={!expanded}>{visited.has(file.path) && <FileReview key={`${file.path}:${range}`} file={file} range={range} full={full} />}</div>
        </section>;
      })}
      {!files.length && <p className="review-empty">{translateCurrent('ui.text.4968b73d2ebe')}</p>}
    </div>
  </aside>;
}
