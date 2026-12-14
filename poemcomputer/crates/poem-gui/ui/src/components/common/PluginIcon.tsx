import { useState } from 'react';
import { Plug, Puzzle, Wrench } from 'lucide-react';
import { safePluginIcon } from '../../utils/pluginIcons';
import type { PluginKind } from '../../utils/pluginCatalog';

/** Shared between the store, details, and plugin settings. */
export function PluginIcon({kind, iconUrl, name, size='md'}: {kind:PluginKind;iconUrl?:string|null;name?:string;size?:'sm'|'md'|'lg'}) {
  const [failedUrl, setFailedUrl] = useState<string>();
  const safeUrl = safePluginIcon(iconUrl || undefined);
  const Icon = kind === 'skill' ? Wrench : kind === 'mcp' ? Plug : Puzzle;
  const tone = kind === 'skill' ? '#16a36a' : kind === 'mcp' ? '#1685d1' : '#c27a13';
  return <span className={`flex shrink-0 items-center justify-center overflow-hidden rounded-xl ${size==='lg'?'h-20 w-20':size==='sm'?'h-8 w-8':'h-12 w-12'}`} style={{background:`color-mix(in srgb, ${tone} 12%, var(--color-bg-secondary))`,color:tone,border:'1px solid var(--color-border)'}}>
    {safeUrl && failedUrl !== safeUrl ? <img src={safeUrl} alt={name || ''} decoding="async" referrerPolicy="no-referrer" className="h-full w-full object-contain" onError={()=>setFailedUrl(safeUrl)} /> : <Icon className={size==='lg'?'h-9 w-9':size==='sm'?'h-4 w-4':'h-6 w-6'} aria-hidden="true" />}
  </span>;
}
