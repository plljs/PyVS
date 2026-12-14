import { useAppUpdateStore } from '../../stores/useAppUpdateStore';

export function AppUpdatePanel() {
  const update = useAppUpdateStore();
  const busy = ['checking', 'downloading', 'installing'].includes(update.phase);
  return <section className="about-meta" aria-label="应用更新">
    <h3>应用更新{update.version ? ` · v${update.version}` : ''}</h3>
    <div className="flex flex-wrap gap-4 my-3">
      <label><input type="checkbox" checked={update.autoCheck} onChange={event => update.setAutoCheck(event.target.checked)} /> 自动检查更新</label>
      <label><input type="checkbox" checked={update.autoDownload} onChange={event => update.setAutoDownload(event.target.checked)} /> 自动下载（使用当前网络）</label>
    </div>
    <p>下载后验证发布签名。安装会关闭并重新启动应用，请先保存工作；会话和设置保留。</p>
    {update.notes && <pre className="whitespace-pre-wrap max-h-40 overflow-auto my-3">{update.notes}</pre>}
    <p role="status" aria-live="polite">{update.message || ({idle: '尚未检查', checking: '正在检查更新…', latest: '当前没有更高版本', available: '有新版本可下载', downloading: `正在下载 ${update.percent === null ? '' : `${update.percent}%`}`, ready: '已通过签名校验，等待安装', installing: '正在启动安装程序…', error: '更新失败'}[update.phase])}</p>
    {update.phase === 'downloading' && <progress className="w-full my-2" max={100} value={update.percent ?? undefined} />}
    <div className="flex gap-3 mt-3">
      <button type="button" className="about-secondary" disabled={busy || update.phase === 'ready'} onClick={() => void update.checkNow()}>检查更新</button>
      {['available', 'error'].includes(update.phase) && update.version && <button type="button" className="about-primary" disabled={busy} onClick={() => void update.download()}>下载更新</button>}
      {update.phase === 'ready' && <button type="button" className="about-primary" onClick={() => { if (window.confirm('保存工作后继续安装？应用将关闭并由安装程序更新。')) void update.install(); }}>安装并重启</button>}
    </div>
  </section>;
}
