import { useEffect, useState, type RefObject } from 'react';
import { useI18n } from '../../i18n';

/** Section shortcuts retain the actual heading as their target, including folded sections. */
export function SettingsPageOutline({ contentRef, activeTab }: { contentRef: RefObject<HTMLDivElement | null>; activeTab: string }) {
  const { t, locale } = useI18n();
  const [headings, setHeadings] = useState<HTMLElement[]>([]);
  useEffect(() => {
    const content = contentRef.current;
    if (!content) return;
    const collect = () => {
      const page = content.querySelector('[data-settings-active="true"]');
      const next = Array.from(page?.querySelectorAll<HTMLElement>('h3, summary[data-settings-section]') ?? [])
        .filter(node => !node.closest('dialog, [hidden]') && (node.tagName === 'SUMMARY' ? !node.parentElement?.parentElement?.closest('details') : !node.parentElement?.closest('details')) && node.textContent?.trim());
      setHeadings(previous => previous.length === next.length && previous.every((node, index) => node === next[index]) ? previous : next);
    };
    collect();
    const observer = new MutationObserver(collect);
    observer.observe(content, { childList: true, subtree: true, attributes: true, attributeFilter: ['hidden'] });
    return () => observer.disconnect();
  }, [activeTab, locale, contentRef]);
  if (headings.length < 2) return null;
  return <nav className="settings-page-outline" aria-label={t('settings.redesign.onThisPage')}>
    <span>{t('settings.redesign.onThisPage')}</span>
    {headings.map((heading, index) => <button type="button" key={index} onClick={() => {
      for (let node = heading.parentElement; node && node !== contentRef.current; node = node.parentElement) {
        if (node instanceof HTMLDetailsElement) node.open = true;
      }
      if (heading.parentElement instanceof HTMLDetailsElement) heading.parentElement.open = true;
      heading.scrollIntoView({ block: 'start', behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
      heading.tabIndex = -1;
      heading.focus({ preventScroll: true });
    }}>{heading.textContent?.trim()}</button>)}
  </nav>;
}
