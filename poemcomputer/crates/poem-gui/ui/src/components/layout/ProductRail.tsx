import { translateCurrent, localizedLabels, useI18n as useLocaleRefresh } from "../../i18n";
import { PluginIcon } from '../common/PluginIcon';
import type { InstalledExtension } from '../../utils/pluginCatalog';
import { Code2, FlaskConical, Moon, Palette, Presentation, Settings, Sun } from 'lucide-react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { PluginSlot } from '../plugins/PluginSlot';
import { applyTheme } from '../../utils/theme';

export type ProductId = 'PoemCode' | 'PoemDesign' | 'PoemScience';

const products: Array<{ id: ProductId; label: string; icon: typeof Code2; description: string }> = localizedLabels([
  { id: 'PoemCode', label: 'PoemCode', icon: Code2, description: "ui.text.8161dadd4517" },
  { id: 'PoemDesign', label: 'PoemDesign', icon: Palette, description: "ui.text.109a74011cb4" },
  { id: 'PoemScience', label: 'PoemScience', icon: FlaskConical, description: "ui.text.b578fdc5f1b4" },
]);

export function ProductRail({ activeProduct, onSelect, plugins = [], activePlugin, onPluginSelect }: { activeProduct: ProductId; onSelect: (id: ProductId) => void; plugins?: InstalledExtension[]; activePlugin?: string; onPluginSelect?: (item: InstalledExtension) => void }) {
  useLocaleRefresh();
  const { config, updateConfig, saveConfigPatch } = useConfigStore();
  const { openSettings } = useUIStore();
  const toggleTheme = () => {
    const next = config?.theme === 'dark' ? 'light' : 'dark';
    updateConfig({ theme: next });
    applyTheme(next);
    if (config) void saveConfigPatch({ theme: next }).catch(() => undefined);
  };
  return (
    <aside className="product-rail glass-bar flex w-[64px] min-w-[64px] flex-col items-center py-3">
      <div className="flex min-h-0 flex-1 flex-col items-center gap-2 overflow-y-auto">
        {products.map(({ id, label, icon: Icon, description }) => (
          <button key={id} type="button" onClick={() => onSelect(id)} className={`product-rail-item ${!activePlugin && activeProduct === id ? 'is-active' : ''}`} title={`${label} · ${description}`} aria-current={!activePlugin && activeProduct === id ? 'page' : undefined}>
            <Icon className="product-rail-icon" />
            <span>{label.replace('Poem', '')}</span>
          </button>
        ))}
        {plugins.filter(item=>item.ui?.navigation==='product-rail').map(item=><button key={item.id} type="button" className={`product-rail-item ${activePlugin===item.id?'is-active':''}`} aria-current={activePlugin===item.id?'page':undefined} title={item.ui?.title || item.name} onClick={()=>onPluginSelect?.(item)}><span className="grid h-8 w-8 place-items-center">{!item.iconUrl&&item.ui?.icon==='presentation'?<Presentation className="product-rail-icon"/>:<PluginIcon size="sm" kind={item.kind} iconUrl={item.iconUrl} name={item.name}/>}</span><span className="max-w-full truncate" style={{fontSize:9}}>{item.ui?.title || item.name}</span></button>)}
        <PluginSlot name="rail.products" className="contents" />
      </div>
      <div className="mt-auto flex flex-col items-center gap-2">
        <PluginSlot name="rail.footer" className="contents" />
        {activeProduct === 'PoemCode' && (
          <>
            <button type="button" onClick={toggleTheme} className="ui-icon-button" title={translateCurrent("ui.text.7a1604323e8b")}>{config?.theme === 'dark' ? <Moon className="product-rail-icon" /> : <Sun className="product-rail-icon" />}</button>
            <button type="button" onClick={() => openSettings()} className="ui-icon-button" title={translateCurrent("ui.text.df3d58c7d84b")}><Settings className="product-rail-icon" /></button>
          </>
        )}
      </div>
    </aside>
  );
}
