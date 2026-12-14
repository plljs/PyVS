import React, { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { mockIPC } from '@tauri-apps/api/mocks';
import { FileChangesWorkspace } from './src/components/layout/FileChangesWorkspace';
import { DetailTabs } from './src/components/layout/DetailTabs';
import { useConfigStore } from './src/stores/useConfigStore';
import { initializeI18n } from './src/i18n';
import { applyAppearance } from './src/utils/appearance';
import { useSessionStore } from './src/stores/useSessionStore';
import type { FileChange } from './src/utils/fileChanges';
import resizableSource from './src/components/layout/ResizableWorkspace.tsx?raw';
import './src/index.css';

mockIPC((cmd, payload) => {
  if (cmd === 'gui_load_locale') return fetch(`/resources/language/${payload.locale}.json`).then(response => response.json());
  return null;
}, { shouldMockEvents: true });
useConfigStore.setState({ config: { language: 'zh-CN', working_directory: 'D:/repo' } as any });
useSessionStore.setState({ sessions: [{ id: 'review-fixture', working_directory: 'D:/repo' } as any] });
await initializeI18n();
document.documentElement.classList.add('dark');
document.documentElement.dataset.theme = 'dark';
applyAppearance();
const commentBefore = ['/* A multiline comment', ...Array.from({length:9}, (_,index)=>` * context ${index}`), ' * original comment', ' */', 'export const count = 1;', ''].join('\n');
const commentAfter = commentBefore.replace('original comment', 'updated comment').replace('count = 1', 'count = 2');
const files: FileChange[] = [
  { path:'D:/repo/src/components/input/InputComposer.tsx', before:'export const color = "white";\n', after:'export const color = "gray";\n', created:false },
  { path:'D:/repo/src/components/input/PermissionPresetPicker.tsx', before:'const enabled = false;\n', after:'const enabled = true;\n', created:false },
  { path:'D:/repo/src/components/layout/MainLayout.tsx', before:commentBefore, after:commentAfter, created:false, revisions:[{before:commentBefore,after:commentBefore.replace('original comment','updated comment'),toolName:'Edit'},{before:commentBefore.replace('original comment','updated comment'),after:commentAfter,toolName:'Edit'}] },
  { path:'D:/repo/src/components/layout/ResizableWorkspace.tsx', before:'', after:resizableSource, created:true },
  { path:'D:/repo/notes/no-extension', before:'A removed line\nSecond removed line\n', after:'', created:false },
  { path:'D:/repo/src/a-very-long-directory-name/another-directory/AnExtremelyLongFileNameForCheckingNarrowPanes.tsx', before:'const value = "old";\r\n', after:'const value = "new";\r\n', created:false },
];

function Fixture() {
  const [dark, setDark] = useState(true);
  const [narrow, setNarrow] = useState(false);
  const [active, setActive] = useState('changes');
  const [tabs, setTabs] = useState([{id:'notes',title:'SANDBOX_REVIEW',path:'notes.md'},{id:'rust',title:'windows_metadata',path:'windows_metadata.rs'}]);
  const [closed, setClosed] = useState(false);
  const [large, setLarge] = useState(false);
  useEffect(() => {
    const open = (event: Event) => {
      const resource = (event as CustomEvent).detail;
      setTabs(current => [...current.filter(tab=>tab.id!==resource.id),{id:resource.id,title:resource.title,path:resource.target}]);
      setActive(resource.id);
    };
    window.addEventListener('poemai:open-resource',open);
    return () => window.removeEventListener('poemai:open-resource',open);
  }, []);
  const largeSource = `${'// very long source line '.repeat(10000)}\nexport const afterBudget = "still visible";\n`;
  const selection = {sessionId:'review-fixture',messageId:'review-fixture',files:large?[{path:'D:/repo/generated.ts',before:'',after:largeSource,created:true}]:files,selectedPath:large?'D:/repo/generated.ts':files[3].path};
  return <div className="h-screen flex flex-col" style={{background:'var(--color-bg-main)'}}>
    <div className="flex gap-4 px-4 py-2 text-xs">
      <button onClick={()=>{document.documentElement.classList.toggle('dark',!dark);document.documentElement.dataset.theme=dark?'light':'dark';setDark(!dark);}}>切换主题</button>
      <button onClick={()=>setNarrow(!narrow)}>切换窄栏</button>
      <button onClick={()=>setLarge(!large)}>切换大文件</button>
      <button onClick={()=>{useConfigStore.setState({config:{...useConfigStore.getState().config!,language:'en-US'}});}}>English</button>
    </div>
    {closed?<p>面板已关闭</p>:<div className="chat-workspace flex flex-col flex-1 min-h-0" style={{width:narrow?320:'100%',maxWidth:1000,marginInline:'auto',border:'1px solid var(--color-border-strong)'}}>
      <section data-detail-session="review-fixture" className="flex flex-col min-h-0 flex-1">
        <DetailTabs tabs={[...tabs.map(tab=>({...tab,kind:'resource' as const,onSelect:()=>setActive(tab.id),onClose:()=>{setTabs(current=>current.filter(t=>t.id!==tab.id));setActive('changes');}})),{id:'changes',kind:'changes',title:'变更',onSelect:()=>setActive('changes'),onClose:()=>setClosed(true)}]} activeId={active} onCloseAll={()=>setClosed(true)}/>
        <div className={active==='changes'?'flex flex-col flex-1 min-h-0':'hidden'}><FileChangesWorkspace key={large?'large':'normal'} selection={selection} onClose={()=>setClosed(true)}/></div>
        {active!=='changes'&&<div className="p-5">已打开：{tabs.find(tab=>tab.id===active)?.path}</div>}
      </section>
    </div>}
  </div>;
}
createRoot(document.getElementById('root')!).render(<React.StrictMode><Fixture/></React.StrictMode>);
