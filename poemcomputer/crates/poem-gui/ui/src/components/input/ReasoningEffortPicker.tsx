import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, localizedLabels, useI18n as useLocaleRefresh } from "../../i18n";
import type React from 'react';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore } from '../../stores/useConfigStore';
export const reasoningOptions = localizedLabels([
  ['low', "ui.text.dab4ad500f41", "ui.text.e983d7a95c40"], ['medium', "ui.text.c7092c51fdcf", "ui.text.ca9416edb6c5"],
  ['high', "ui.text.b1c27820fec2", "ui.text.755bc3642163"], ['xhigh', "ui.text.392d0dceb459", "ui.text.7f81621b3290"], ['max', 'Max', "ui.text.236b309aeca1"],
] as const);
export function ReasoningEffortPanel() {
  useLocaleRefresh();
  const config = useConfigStore(state => state.config);
  const [levels, setLevels] = useState<string[] | null>(null);
  const [error, setError] = useState('');
  // 弹窗内的修改只保存在本地状态；弹窗关闭（组件卸载）时才合并为一次磁盘写入
  const initial = useRef<string | null>(config?.custom_reasoning_effort ?? null);
  const [selected, setSelected] = useState<string | null>(initial.current);
  const latest = useRef(selected);
  latest.current = selected;
  useEffect(() => () => {
    if (latest.current === initial.current) return;
    void useConfigStore.getState().saveConfigPatch({ custom_reasoning_effort: latest.current }).catch(() => undefined);
  }, []);
  useEffect(() => {
    let active = true;
    setLevels(null); setError('');
    if (config?.model) void invoke<string[]>('reasoning_effort_levels', { model: config.model }).then(result => { if (active) setLevels(result); }).catch(reason => { if (active) setError(formatInvokeError(reason)); });
    return () => { active = false; };
  }, [config?.model]);
  const last = reasoningOptions.length - 1;
  const [pos, setPos] = useState<number | null>(null);
  const dirty = useRef(false);
  const supported = (id: string) => !levels || levels.includes(id);
  const nearestIndex = (value: number) => {
    let best = -1;
    reasoningOptions.forEach(([id], index) => { if (supported(id) && (best < 0 || Math.abs(index - value) < Math.abs(best - value))) best = index; });
    return best < 0 ? Math.round(value) : best;
  };
  const selectedIndex = Math.max(0, reasoningOptions.findIndex(item => item[0] === (selected ?? 'medium')));
  const value = pos ?? selectedIndex;
  const draftIndex = Math.max(0, Math.min(last, Math.round(value)));
  const shown = reasoningOptions[draftIndex];
  // 拖动/按键结束时吸附到最近的可用档位（只更新本地状态）
  const commit = () => {
    if (!dirty.current) return;
    dirty.current = false;
    const index = nearestIndex(value);
    setPos(null);
    setSelected(reasoningOptions[index][0]);
  };
  const onKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    const delta = event.key === 'ArrowRight' || event.key === 'ArrowUp' ? 1 : event.key === 'ArrowLeft' || event.key === 'ArrowDown' ? -1 : 0;
    const target = event.key === 'Home' ? 0 : event.key === 'End' ? last : delta ? Math.max(0, Math.min(last, draftIndex + delta)) : null;
    if (target === null) return;
    event.preventDefault(); dirty.current = true; setPos(target);
  };
  const choose = (level: string | null) => { setPos(null); setSelected(level); };
  return <div className="effort-panel border-t border-[var(--color-border)] pt-1" role="group" aria-label={translateCurrent("ui.text.9c41b3a9e12a")}>
      <div className="px-3 pt-2 text-xs font-medium opacity-70">{translateCurrent("ui.text.9c41b3a9e12a")}</div>
      <label className="flex items-center justify-between gap-3 rounded-lg p-3"><span className="text-sm">{translateCurrent("ui.text.41a62c563a08")}</span><input type="checkbox" role="switch" aria-label={translateCurrent("ui.text.41a62c563a08")} checked={Boolean(selected)} disabled={!selected && !levels?.length} onChange={event => choose(event.target.checked ? (levels?.includes('medium') ? 'medium' : levels?.[0] || null) : null)} /></label>
      {selected && <div className="effort-slider px-3 pb-3">
        <div className="mb-2 flex items-baseline justify-between"><span className="text-sm font-medium">{shown?.[1] || selected}</span><span className="text-xs opacity-65">{shown?.[2]}</span></div>
        <input type="range" min={0} max={last} step={0.01} value={value} 
          aria-label={translateCurrent("ui.text.f6bc53db4f53")} aria-valuetext={shown?.[1]}
          style={{ '--effort-fill': `${(value / last) * 100}%` } as React.CSSProperties}
          onChange={event => { dirty.current = true; setPos(Number(event.target.value)); }}
          onKeyDown={onKeyDown} onPointerUp={commit} onPointerCancel={commit} onKeyUp={commit} onBlur={commit} />
        <div className="effort-ticks" aria-hidden="true">{reasoningOptions.map(([id, name], index) => <span key={id} className={`${index <= draftIndex ? 'is-active' : ''} ${levels && !levels.includes(id) ? 'is-disabled' : ''}`} onClick={() => { if (supported(id)) choose(id); }}>{name}</span>)}</div>
      </div>}
      {error && <p role="alert" className="px-3 py-2 text-xs text-[var(--color-danger)]">{error}</p>}
  </div>;
}
