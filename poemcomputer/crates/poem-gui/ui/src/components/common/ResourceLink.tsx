import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useUIStore, type SettingsTab } from '../../stores/useUIStore';
import { Children, isValidElement, type ReactNode } from 'react';
import { resourceTarget, MCP_CONSENT_LINK, settingsLinkRegExp, type ResourceSelection } from '../../utils/resourceLinks';
import { usePanelStore } from '../../stores/usePanelStore';
import { useSessionStore } from '../../stores/useSessionStore';
function plainText(children:ReactNode):string {return Children.toArray(children).map(child=>isValidElement<{children?:ReactNode}>(child)?plainText(child.props.children):String(child)).join('');}
export function ResourceLink({href,children,sessionId,basePath}:{href?:string;children?:ReactNode;sessionId?:string;basePath?:string}) {
  useLocaleRefresh();
  const settingsTab = href?.match(settingsLinkRegExp());
  if (settingsTab) return <a href={href} title={href} onClick={event => {
    event.preventDefault(); event.stopPropagation();
    useUIStore.getState().openSettings(settingsTab[1] as SettingsTab);
  }}>{children}</a>;
  const consent = href?.match(MCP_CONSENT_LINK);
  if (consent) return <a href={href} title={href} onClick={event => {
    event.preventDefault(); event.stopPropagation();
    useUIStore.getState().requestMcpConsent(decodeURIComponent(consent[2]), consent[1].toLowerCase() as 'grant' | 'revoke');
  }}>{children}</a>;
  if (href?.startsWith('poemai://sessions/')) return <a href={href} title={href} onClick={async event => {
    event.preventDefault(); event.stopPropagation();
    const url = new URL(href); const id = url.pathname.slice(1);
    try { await usePanelStore.getState().openSession(id); }
    catch (error) { useUIStore.getState().addToast({ type: 'error', message: translateCurrent("ui.text.9ac4a32b6451", { p0: formatInvokeError(error) }) }); }
  }}>{children}</a>;
  const resource=resourceTarget(href,plainText(children));
  if(resource?.kind==='file'&&basePath&&!/^(?:[a-z]:[\\/]|[\\/]|file:)/i.test(resource.target))resource.target=basePath.replace(/[\\/][^\\/]+$/,'/')+resource.target;
  if (!resource) return <span>{children}</span>;
  return <a href={resource.target} title={resource.target} onClick={event=>{
    event.preventDefault();event.stopPropagation();
    const panels=usePanelStore.getState();
    const owner=sessionId || panels.panels.find(panel=>panel.id===panels.activePanelId)?.sessionId || useSessionStore.getState().currentSession?.id;
    if (!owner) return;
    const selection:ResourceSelection={sessionId:owner,id:`${owner}:${resource.kind}:${resource.target}`,target:resource.target,kind:resource.kind,title:plainText(children)||resource.target.split(/[\\/]/).pop()||resource.target};
    window.dispatchEvent(new CustomEvent('poemai:open-resource',{detail:selection}));
  }}>{children}</a>;
}
