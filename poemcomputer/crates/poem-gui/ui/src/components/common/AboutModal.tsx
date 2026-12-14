import { translateCurrent, localizedLabels, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useId, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { X, Github, ArrowUpRight, Copy, Check, Terminal, Files, Network, Database, ShieldCheck } from 'lucide-react';
import { writeClipboardText } from '../../services/clipboardService';
import { AppUpdatePanel } from './AppUpdatePanel';

const projectUrl = 'https://github.com/JensenLi/poemcli';
const capabilities = localizedLabels([
  { icon: Terminal, title: "ui.text.a07b057ff7b0", text: "ui.text.33f6221e0c69" },
  { icon: Files, title: "ui.text.0f70622e72e6", text: "ui.text.6429b7f2133f" },
  { icon: Network, title: "ui.text.85c636e45dc2", text: "ui.text.34e9cb1af32b" },
  { icon: Database, title: "ui.text.51ba3e468d73", text: "ui.text.5e3ca807839c" },
]);

export function AboutModal({ onClose }: { onClose: () => void }) {
  useLocaleRefresh();
  const [version, setVersion] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [copyStatus, setCopyStatus] = useState('');
  const dialogRef = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const descriptionId = useId();
  useEffect(() => {
    let alive = true;
    invoke<string>('get_app_version').then(value => { if (alive) setVersion(value?.trim() || null); })
      .catch(() => { if (alive) setVersion(null); }).finally(() => { if (alive) setLoading(false); });
    return () => { alive = false; };
  }, []);
  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialogRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose(); }
      if (event.key !== 'Tab') return;
      const controls = [...(dialogRef.current?.querySelectorAll<HTMLElement>('button:not(:disabled), a[href], input:not(:disabled)') || [])].filter(node => node.getClientRects().length > 0);
      const first = controls[0], last = controls[controls.length - 1];
      if (!first) { event.preventDefault(); return; }
      if (event.shiftKey && (document.activeElement === first || document.activeElement === dialogRef.current)) { event.preventDefault(); last.focus(); }
      else if (!event.shiftKey && (document.activeElement === last || document.activeElement === dialogRef.current)) { event.preventDefault(); first.focus(); }
    };
    window.addEventListener('keydown', onKey);
    return () => { window.removeEventListener('keydown', onKey); if (previous?.isConnected) previous.focus(); };
  }, [onClose]);
  const copyInfo = async () => {
    try { await writeClipboardText(translateCurrent("ui.text.c4e8fa3913e2", { p0: version ? 'v' + version : translateCurrent('ui.about.unknownVersion'), p1: projectUrl })); setCopyStatus(translateCurrent("ui.text.1ad0abc8e243")); }
    catch { setCopyStatus(translateCurrent("ui.text.86ee28991b99")); }
  };
  return <div className="about-overlay fixed inset-0" onClick={event => { if (event.target === event.currentTarget) onClose(); }}>
      <div ref={dialogRef} tabIndex={-1} role="dialog" aria-modal="true" aria-labelledby={titleId} aria-describedby={descriptionId} className="about-dialog">
      <header className="about-topbar"><span>{translateCurrent('ui.about.eyebrow')}</span><button type="button" className="about-icon-button" onClick={onClose} aria-label={translateCurrent("ui.text.2f3166b5ab28")} title={translateCurrent("ui.text.3fd47edce45b")}><X size={18}/></button></header>
      <div className="about-scroll">
        <AppUpdatePanel />
        <section className="about-hero">
          <div className="about-brandmark" aria-hidden="true">P<span>✦</span></div>
          <div className="about-brand"><div className="about-brand-line"><h2 id={titleId}>PoemAI</h2><span className="about-version" aria-live="polite">{loading ? translateCurrent("ui.text.a39ee4f07eaf") : version ? `v${version}` : translateCurrent("ui.text.4f14043eeba3")}</span></div><p className="about-tagline">{translateCurrent("ui.text.03b2397b5055")}</p></div>
          <p id={descriptionId} className="about-intro">{translateCurrent("ui.text.b551ecc19104")}</p>
        </section>
        <section className="about-capabilities" aria-label={translateCurrent("ui.text.c566038969bf")}>{capabilities.map(({icon: Icon,title,text}) => <article key={title} className="about-capability"><Icon size={18} aria-hidden="true"/><div><h3>{title}</h3><p>{text}</p></div></article>)}</section>
        <section className="about-connection"><ShieldCheck size={18} aria-hidden="true"/><div><h3>{translateCurrent("ui.text.e0ed74b146f3")}</h3><p>{translateCurrent("ui.text.3704c1babb63")}</p></div></section>
        <section className="about-meta" aria-label={translateCurrent("ui.text.31d713a6f810")}><dl><div><dt>{translateCurrent("ui.text.7d4146ca0827")}</dt><dd>JensenLi</dd></div><div><dt>{translateCurrent("ui.text.1b2ad79bbbda")}</dt><dd>MIT</dd></div><div><dt>{translateCurrent("ui.text.f8e63344732a")}</dt><dd>{translateCurrent("ui.text.fdaa9c85c038")}</dd></div></dl><div className="about-stack" aria-label={translateCurrent("ui.text.265b45019e65")}>{['Rust','Tauri','React','TypeScript'].map(name=><span key={name}>{name}</span>)}</div></section>
      </div>
      <footer className="about-footer"><div><button type="button" className="about-secondary" disabled={loading} onClick={()=>void copyInfo()}>{copyStatus === translateCurrent('ui.text.1ad0abc8e243') ? <Check size={15}/> : <Copy size={15}/>}{translateCurrent("ui.text.2d1ec50caf71")}</button><span role="status" className="about-copy-status">{copyStatus}</span></div><a className="about-primary" href={projectUrl} target="_blank" rel="noreferrer"><Github size={16}/>{translateCurrent("ui.text.b07a14075488")}<ArrowUpRight size={14}/></a></footer>
    </div>
  </div>;
}
