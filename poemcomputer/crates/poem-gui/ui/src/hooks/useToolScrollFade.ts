import { useEffect, useRef } from 'react';

/** Fade only edges with hidden vertical content, including nested tool panes. */
export function useToolScrollFade(enabled: boolean) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const root = ref.current;
    if (!enabled || !root) return;
    let frame = 0;
    const panes = () => [root, ...root.querySelectorAll<HTMLElement>('.process-tool-row > div, .process-tool-row .overflow-auto')];
    const refresh = () => {
      frame = 0;
      for (const pane of panes()) {
        const scrollable = /auto|scroll/.test(getComputedStyle(pane).overflowY) && pane.scrollHeight > pane.clientHeight + 1;
        const top = scrollable && pane.scrollTop > 1;
        const bottom = scrollable && pane.scrollHeight - pane.clientHeight - pane.scrollTop > 1;
        const value = top ? (bottom ? 'both' : 'top') : (bottom ? 'bottom' : 'none');
        if (pane.dataset.toolScrollFade !== value) pane.dataset.toolScrollFade = value;
      }
    };
    const schedule = () => { if (!frame) frame = requestAnimationFrame(refresh); };
    const resize = new ResizeObserver(schedule);
    const observeSizes = () => {
      resize.disconnect();
      for (const pane of panes()) resize.observe(pane);
      for (const row of root.children) resize.observe(row);
      schedule();
    };
    const mutation = new MutationObserver(observeSizes);
    mutation.observe(root, { childList: true, subtree: true, characterData: true });
    root.addEventListener('scroll', schedule, true);
    observeSizes();
    return () => {
      mutation.disconnect(); resize.disconnect();
      root.removeEventListener('scroll', schedule, true);
      cancelAnimationFrame(frame);
    };
  }, [enabled]);
  return ref;
}
