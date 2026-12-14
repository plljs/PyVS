import {useCallback,useState} from 'react';
import {createRoot} from 'react-dom/client';
import {AboutModal} from './src/components/common/AboutModal';
import './src/index.css';
(window as any).__TAURI_INTERNALS__={invoke:async(command:string,args:any)=>{
  if(command==='get_app_version'){if(location.search.includes('fail'))throw Error('fixture offline');return '0.9.0-fixture';}
  if(command==='write_clipboard_text'){(window as any).aboutCopied=args.text;return;}
}};
function Fixture(){const [open,setOpen]=useState(false);const close=useCallback(()=>setOpen(false),[]);
return <main style={{padding:40,minHeight:'100vh',background:'repeating-linear-gradient(30deg,#203147,#203147 40px,#27232e 40px,#27232e 80px)'}}><button onClick={()=>setOpen(true)}>打开关于</button><p>背景工作区 · 文件与工具执行日志</p>{open&&<AboutModal onClose={close}/>}</main>;}
createRoot(document.getElementById('root')!).render(<Fixture/>);
