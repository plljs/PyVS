import { translateCurrent } from "../../i18n";
import { Component, type ErrorInfo, type ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
export function reportUiError(message: string) {
  console.error('[gui-render]', message);
  void invoke('report_frontend_error', { message: message.slice(0, 16000) }).catch(error => console.warn('[gui-render] error log unavailable', error));
}
export class AppErrorBoundary extends Component<{children:ReactNode},{error:string|null}> {
  state:{error:string|null}={error:null};
  static getDerivedStateFromError(error:unknown){return {error:error instanceof Error?error.message:String(error)};}
  componentDidCatch(error:Error,info:ErrorInfo){reportUiError(`${error.stack||error.message}\n${info.componentStack||''}`);}
  render(){if(!this.state.error)return this.props.children;return <main style={{padding:32,color:'var(--color-text-primary, #ddd)',background:'var(--color-bg-main, #181818)',minHeight:'100vh'}} role="alert"><h1>{translateCurrent("ui.text.2614ac6d5626")}</h1><p>{translateCurrent("ui.text.fa82cb7663ce")}</p><pre style={{whiteSpace:'pre-wrap',maxHeight:'40vh',overflow:'auto'}}>{this.state.error}</pre><button onClick={()=>this.setState({error:null})}>{translateCurrent("ui.text.b5078ba50bbf")}</button></main>;}
}