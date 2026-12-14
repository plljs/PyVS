import {useEffect,useRef,useState} from 'react';
import {getDocument,GlobalWorkerOptions,type PDFDocumentProxy} from 'pdfjs-dist';
import workerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';
import {ChevronLeft,ChevronRight,Minus,Plus,Loader2} from 'lucide-react';
import {useI18n} from '../../i18n';
GlobalWorkerOptions.workerSrc=workerUrl;
export function PdfPreview({content,title}:{content:string;title:string}){
 const {t}=useI18n();const canvas=useRef<HTMLCanvasElement>(null),container=useRef<HTMLDivElement>(null);
 const [pdf,setPdf]=useState<PDFDocumentProxy|null>(null),[page,setPage]=useState(1),[zoom,setZoom]=useState(1),[width,setWidth]=useState(800),[busy,setBusy]=useState(true),[error,setError]=useState(''),[needsPassword,setNeedsPassword]=useState(false),[password,setPassword]=useState('');
 const updatePassword=useRef<((password:string)=>void)|null>(null);
 useEffect(()=>{
  let active=true;setPdf(null);setError('');setPage(1);setBusy(true);setNeedsPassword(false);setPassword('');
  let task:ReturnType<typeof getDocument>|undefined;
  try{
   if(!content.startsWith('data:application/pdf;base64,'))throw new Error('Invalid PDF preview data');
   const bytes=Uint8Array.from(atob(content.slice(content.indexOf(',')+1)),c=>c.charCodeAt(0));
   const base=new URL('pdfjs/',document.baseURI).href;
   task=getDocument({data:bytes,useSystemFonts:true,cMapUrl:base+'cmaps/',cMapPacked:true,standardFontDataUrl:base+'standard_fonts/',wasmUrl:base+'wasm/'});
   task.onPassword=(callback:(value:string)=>void)=>{if(active){updatePassword.current=callback;setNeedsPassword(true);setBusy(false);}};
   void task.promise.then(value=>{if(active){setPdf(value);setNeedsPassword(false);}}).catch(reason=>{if(active){setError(String(reason.message||reason));setBusy(false);}});
  }catch(reason){setError(String(reason));setBusy(false);}
  return()=>{active=false;updatePassword.current=null;void task?.destroy();};
 },[content]);
 useEffect(()=>{if(!container.current)return;const observer=new ResizeObserver(entries=>setWidth(entries[0].contentRect.width));observer.observe(container.current);return()=>observer.disconnect();},[]);
 useEffect(()=>{
  if(!pdf||!canvas.current)return;
  let active=true,render:ReturnType<Awaited<ReturnType<PDFDocumentProxy['getPage']>>['render']>|undefined;
  setBusy(true);setError('');
  void pdf.getPage(page).then(async value=>{
   if(!active||!canvas.current)return;
   const initial=value.getViewport({scale:1});const scale=Math.min(3,Math.max(.001,(width-32)/initial.width)*zoom,8192/initial.width,8192/initial.height);
   const viewport=value.getViewport({scale});const ratio=Math.min(window.devicePixelRatio||1,2,Math.sqrt(16000000/(viewport.width*viewport.height)));
   const output=canvas.current;output.width=Math.ceil(viewport.width*ratio);output.height=Math.ceil(viewport.height*ratio);output.style.width=viewport.width+'px';output.style.height=viewport.height+'px';
   const context=output.getContext('2d');if(!context)throw new Error('Canvas is unavailable');
   render=value.render({canvas:output,canvasContext:context,viewport,transform:ratio===1?undefined:[ratio,0,0,ratio,0,0]});await render.promise;
  }).catch(reason=>{if(active&&reason.name!=='RenderingCancelledException')setError(String(reason.message||reason));}).finally(()=>{if(active)setBusy(false);});
  return()=>{active=false;render?.cancel();};
 },[pdf,page,zoom,width]);
 return <div ref={container} className="flex h-full min-h-[300px] min-w-0 flex-col" aria-label={t('plugins.pdf.preview')}>
  <div className="sticky top-0 z-10 flex shrink-0 flex-wrap items-center justify-center gap-3 rounded-lg border border-[var(--color-border)] p-2 text-xs" style={{background:'var(--color-bg-primary)'}}>
   <button aria-label={t('plugins.pdf.previous')} disabled={!pdf||page===1} onClick={()=>setPage(p=>p-1)}><ChevronLeft size={16}/></button>
   <label>{t('plugins.pdf.page')} <input aria-label={t('plugins.pdf.page')} type="number" min={1} max={pdf?.numPages||1} value={page} disabled={!pdf} onChange={e=>setPage(Math.max(1,Math.min(pdf?.numPages||1,Number(e.target.value)||1)))} className="themed-input w-14 rounded border px-2 py-1"/> / {pdf?.numPages||'—'}</label>
   <button aria-label={t('plugins.pdf.next')} disabled={!pdf||page>=pdf.numPages} onClick={()=>setPage(p=>p+1)}><ChevronRight size={16}/></button>
   <button aria-label={t('plugins.pdf.zoomOut')} disabled={zoom<=.5} onClick={()=>setZoom(z=>Math.max(.5,z-.25))}><Minus size={16}/></button><span>{Math.round(zoom*100)}%</span><button aria-label={t('plugins.pdf.zoomIn')} disabled={zoom>=3} onClick={()=>setZoom(z=>Math.min(3,z+.25))}><Plus size={16}/></button>
   {busy&&<Loader2 aria-label={t('plugins.pdf.loading')} size={14} className="animate-spin"/>}
  </div>
  {needsPassword&&<form className="flex gap-2 p-4" onSubmit={e=>{e.preventDefault();setBusy(true);updatePassword.current?.(password);setPassword('');}}><input aria-label={t('plugins.pdf.password')} type="password" value={password} onChange={e=>setPassword(e.target.value)} className="themed-input rounded border p-2"/><button type="submit">{t('plugins.pdf.unlock')}</button></form>}
  {error&&<p role="alert" className="p-4 text-sm text-red-500">{error}</p>}
  <div className="min-h-0 flex-1 overflow-auto p-4" style={{background:'#5552'}}><canvas ref={canvas} aria-label={title+' · '+page} className="mx-auto shadow-lg"/></div>
 </div>;
}
