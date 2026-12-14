import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { EditedFilesCard } from './src/components/conversation/EditedFilesCard';
import { FileChangesWorkspace, type FileChangesSelection } from './src/components/layout/FileChangesWorkspace';
import type { ToolResult } from './src/stores/useMessageStore';
import './src/index.css';
document.documentElement.dataset.theme = 'dark';
const actionCalls: unknown[] = [];
(window as any).__TAURI_INTERNALS__ = { invoke: async (command: string, args: unknown) => { actionCalls.push({command, args}); } };
function edit(path: string, content: string): ToolResult {
  return {tool_use_id: path, tool_name:'Write', success:true, status:'complete', result:{filePath:path,originalFile:'old\n',content}};
}
function Fixture() {
  const [streaming,setStreaming] = useState(true);
  const [tools,setTools] = useState([edit('D:/fixture/alpha.rs','new\nextra\n')]);
  const [selection,setSelection] = useState<FileChangesSelection>();
  useEffect(() => {
    const open = (e: Event) => setSelection((e as CustomEvent<FileChangesSelection>).detail);
    const update = (e: Event) => { const d=(e as CustomEvent<FileChangesSelection>).detail; setSelection(s=>s?.sessionId===d.sessionId&&s?.messageId===d.messageId?{...s,files:d.files}:s); };
    window.addEventListener('poemai:open-file-changes',open); window.addEventListener('poemai:update-file-changes',update);
    (window as any).capsuleFixture={
      append:()=>setTools(t=>[...t,edit('D:/fixture/beta.ts','beta\n')]),
      finish:()=>setStreaming(false), actionCalls,
      foreign:()=>window.dispatchEvent(new CustomEvent('poemai:update-file-changes',{detail:{sessionId:'other-session',messageId:'turn',files:[]}})),
    };
    return()=>{window.removeEventListener('poemai:open-file-changes',open);window.removeEventListener('poemai:update-file-changes',update);};
  },[]);
  return <main className="dark" style={{display:'flex',minHeight:'100vh',background:'var(--color-bg-main)',color:'var(--color-text-primary)'}}>
    <section style={{flex:1,padding:32}}><p>正在检查并更新文件…</p><EditedFilesCard tools={tools} messageId="turn" sessionId="owner-session" readOnly streaming={streaming}/></section>
    {selection&&<section style={{width:'55%',display:'flex'}}><FileChangesWorkspace key={selection.messageId} selection={selection} onClose={()=>setSelection(undefined)}/></section>}
  </main>;
}
createRoot(document.getElementById('root')!).render(<Fixture/>);
