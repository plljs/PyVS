import { currentLocale } from '../../i18n';
import { usePanelStore } from '../../stores/usePanelStore';
import { useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ChevronDown, ChevronRight, Loader2, MessageSquare, Search, X } from 'lucide-react';
import { SearchScope, SearchSortMode, useUIStore } from '../../stores/useUIStore';
import { useI18n } from '../../i18n';

interface SearchResult {
  session_id: string;
  session_title: string;
  working_directory: string;
  message_id: string;
  role: string;
  source: string;
  match_index: number;
  content_preview: string;
  timestamp: number;
}

interface SearchResultGroup {
  sessionId: string;
  sessionTitle: string;
  workingDirectory: string;
  latestTimestamp: number;
  results: SearchResult[];
}

const SEARCH_SCOPE_OPTIONS: Array<{ value: SearchScope; label: string }> = [
  { value: 'answer', label: 'gui.search.scope.answer' },
  { value: 'question', label: 'gui.search.scope.question' },
  { value: 'thinking', label: 'gui.search.scope.thinking' },
  { value: 'tool_call', label: 'gui.search.scope.tool_call' },
  { value: 'todo', label: 'gui.search.scope.todo' },
];

const SEARCH_SORT_OPTIONS: Array<{ value: SearchSortMode; label: string }> = [
  { value: 'time', label: 'gui.search.sort.time' },
  { value: 'title', label: 'gui.search.sort.title' },
  { value: 'working_directory', label: 'gui.search.sort.working_directory' },
  { value: 'working_directory_time', label: 'gui.search.sort.working_directory_time' },
];

function getResultRoleLabel(role: string) {
  if (role === 'session') return 'gui.search.role.session';
  if (role === 'user') return 'gui.search.role.user';
  if (role === 'assistant') return 'gui.search.role.assistant';
  if (role === 'system') return 'gui.search.role.system';
  if (role === 'tool') return 'gui.search.role.tool';
  return role || 'gui.search.role.message';
}

function getResultSourceLabel(result: SearchResult) {
  if (result.source === 'session') return 'gui.search.source.session';
  if (result.source === 'answer') return 'gui.search.source.answer';
  if (result.source === 'question') return 'gui.search.source.question';
  if (result.source === 'thinking') return 'gui.search.source.thinking';
  if (result.source === 'tool_call') return 'gui.search.source.tool_call';
  if (result.source === 'todo') return 'gui.search.source.todo';
  return getResultRoleLabel(result.role);
}

function compareText(left: string, right: string) {
  return left.localeCompare(right, 'zh-Hans-CN', { sensitivity: 'base', numeric: true });
}

function groupSearchResults(results: SearchResult[], sortMode: SearchSortMode): SearchResultGroup[] {
  const groups = new Map<string, SearchResultGroup>();

  for (const result of results) {
    const existing = groups.get(result.session_id);
    if (existing) {
      existing.results.push(result);
      existing.latestTimestamp = Math.max(existing.latestTimestamp, result.timestamp);
      if (!existing.workingDirectory && result.working_directory) {
        existing.workingDirectory = result.working_directory;
      }
      continue;
    }

    groups.set(result.session_id, {
      sessionId: result.session_id,
      sessionTitle: result.session_title || 'gui.search.unnamedSession',
      workingDirectory: result.working_directory || '',
      latestTimestamp: result.timestamp,
      results: [result],
    });
  }

  const grouped = Array.from(groups.values());
  for (const group of grouped) {
    group.results.sort((left, right) => right.timestamp - left.timestamp);
  }

  return grouped.sort((left, right) => {
    if (sortMode === 'title') {
      return compareText(left.sessionTitle, right.sessionTitle) || right.latestTimestamp - left.latestTimestamp;
    }
    if (sortMode === 'working_directory') {
      return compareText(left.workingDirectory, right.workingDirectory)
        || compareText(left.sessionTitle, right.sessionTitle)
        || right.latestTimestamp - left.latestTimestamp;
    }
    if (sortMode === 'working_directory_time') {
      return compareText(left.workingDirectory, right.workingDirectory)
        || right.latestTimestamp - left.latestTimestamp
        || compareText(left.sessionTitle, right.sessionTitle);
    }
    return right.latestTimestamp - left.latestTimestamp;
  });
}

function searchResultKey(result: SearchResult, index: number) {
  return `${result.session_id}:${result.message_id || 'session'}:${result.source}:${result.match_index}:${result.timestamp}:${index}`;
}

function regexFromSearchQuery(query: string): RegExp | null {
  const trimmed = query.trim();
  if (!trimmed) return null;

  if (trimmed.startsWith('re:')) {
    const pattern = trimmed.slice(3).trim();
    if (!pattern) return null;
    try {
      return new RegExp(pattern, 'giu');
    } catch {
      return null;
    }
  }

  if (trimmed.startsWith('/') && trimmed.endsWith('/') && trimmed.length > 2) {
    try {
      return new RegExp(trimmed.slice(1, -1), 'giu');
    } catch {
      return null;
    }
  }

  const escaped = trimmed
    .split('')
    .map((char) => {
      if (char === '*') return '[\\s\\S]*?';
      if (char === '?') return '[\\s\\S]';
      return char.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    })
    .join('');

  try {
    return new RegExp(escaped, 'giu');
  } catch {
    return null;
  }
}

function clearSearchKeywordHighlights(root: ParentNode = document) {
  const marks = Array.from(root.querySelectorAll('mark.search-keyword-highlight'));
  for (const mark of marks) {
    const parent = mark.parentNode;
    if (!parent) continue;
    parent.replaceChild(document.createTextNode(mark.textContent || ''), mark);
    parent.normalize();
  }
}

type KeywordHighlightMode = 'single' | 'all';

let searchHighlightCleanupTimer: number | undefined;
let searchNavigationTimer: number | undefined;

function scheduleKeywordHighlightCleanup(delay = 3600) {
  if (searchHighlightCleanupTimer !== undefined) {
    window.clearTimeout(searchHighlightCleanupTimer);
  }
  searchHighlightCleanupTimer = window.setTimeout(() => {
    clearSearchKeywordHighlights(document);
    searchHighlightCleanupTimer = undefined;
  }, delay);
}

function uniqueMessageResults(results: SearchResult[]) {
  const seen = new Set<string>();
  return results.filter((result) => {
    if (!result.message_id || seen.has(result.message_id)) return false;
    seen.add(result.message_id);
    return true;
  });
}

function dispatchSearchExpand(result: SearchResult, query: string) {
  window.dispatchEvent(new CustomEvent('poem-search-navigate', {
    detail: {
      messageId: result.message_id,
      source: result.source,
      query,
    },
  }));
}

function searchScopeRoot(element: Element, source?: string): Element {
  if (!source || source === 'session') return element;
  const scoped = Array.from(element.querySelectorAll(`[data-search-source="${source}"]`));
  if (scoped.length === 0) return element;
  if (scoped.length === 1) return scoped[0];
  return element;
}

function highlightSearchKeywordInElement(
  element: Element,
  query: string,
  targetMatchIndex = 0,
  mode: KeywordHighlightMode = 'single',
  clearExisting = true,
  source?: string,
) {
  if (clearExisting) {
    clearSearchKeywordHighlights(document);
  }
  const regex = regexFromSearchQuery(query);
  if (!regex) return false;
  const root = searchScopeRoot(element, source);

  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const text = node.textContent || '';
      if (!text.trim()) return NodeFilter.FILTER_REJECT;
      const parent = node.parentElement;
      if (!parent) return NodeFilter.FILTER_REJECT;
      if (source && source !== 'session' && !parent.closest(`[data-search-source="${source}"]`)) {
        return NodeFilter.FILTER_REJECT;
      }
      if (parent.closest('button, input, textarea, select, mark.search-keyword-highlight')) {
        return NodeFilter.FILTER_REJECT;
      }
      regex.lastIndex = 0;
      return regex.test(text) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
    },
  });

  const textNodes: Text[] = [];
  while (textNodes.length < 80) {
    const next = walker.nextNode();
    if (!next) break;
    textNodes.push(next as Text);
  }

  const marks: HTMLElement[] = [];
  let seenMatchIndex = 0;
  for (const textNode of textNodes) {
    const text = textNode.textContent || '';
    regex.lastIndex = 0;
    const fragment = document.createDocumentFragment();
    let lastIndex = 0;
    let matched = false;
    let nodeChanged = false;

    for (const match of text.matchAll(regex)) {
      const matchText = match[0];
      const index = match.index ?? 0;
      if (!matchText) continue;
      matched = true;

      const absoluteMatchIndex = seenMatchIndex;
      seenMatchIndex += 1;
      const shouldMark = mode === 'all' || absoluteMatchIndex === targetMatchIndex;
      if (!shouldMark) {
        continue;
      }

      if (index > lastIndex) {
        fragment.appendChild(document.createTextNode(text.slice(lastIndex, index)));
      }

      const mark = document.createElement('mark');
      mark.className = 'search-keyword-highlight';
      mark.textContent = matchText;
      fragment.appendChild(mark);
      marks.push(mark);
      lastIndex = index + matchText.length;
      nodeChanged = true;
    }

    if (!matched || !nodeChanged) continue;
    if (lastIndex < text.length) {
      fragment.appendChild(document.createTextNode(text.slice(lastIndex)));
    }
    textNode.parentNode?.replaceChild(fragment, textNode);
  }

  const targetMark = mode === 'single'
    ? marks[0]
    : marks[Math.max(0, Math.min(targetMatchIndex, marks.length - 1))];
  if (targetMark) {
    targetMark.classList.add('search-keyword-highlight-target');
    if (mode === 'single') {
      targetMark.scrollIntoView({ behavior: 'auto', block: 'center', inline: 'nearest' });
    }
    scheduleKeywordHighlightCleanup();
    return true;
  }
  return false;
}

function highlightAllVisibleResults(results: SearchResult[], query: string) {
  clearSearchKeywordHighlights(document);
  const uniqueResults = uniqueMessageResults(results);
  let firstHighlightedElement: Element | null = null;

  for (const result of uniqueResults) {
    const messageElement = document.querySelector(`[data-message-id="${result.message_id}"]`);
    if (!messageElement) continue;
    messageElement.classList.add('search-highlight');
    window.setTimeout(() => messageElement.classList.remove('search-highlight'), 2000);
    highlightSearchKeywordInElement(messageElement, query, 0, 'all', false);
    firstHighlightedElement ||= messageElement;
  }

  firstHighlightedElement?.scrollIntoView({ behavior: 'auto', block: 'center', inline: 'nearest' });
}

function locateSearchResultWhenReady(result: SearchResult, query: string, attempt = 0) {
  const messageElement = document.querySelector(`[data-message-id="${result.message_id}"]`);
  if (!messageElement) {
    if (attempt < 16) {
      searchNavigationTimer = window.setTimeout(() => locateSearchResultWhenReady(result, query, attempt + 1), 120);
    }
    return;
  }

  if (attempt === 0) {
    dispatchSearchExpand(result, query);
  }

  const highlighted = highlightSearchKeywordInElement(messageElement, query, result.match_index, 'single', true, result.source);
  if (highlighted) {
    messageElement.classList.add('search-highlight');
    window.setTimeout(() => messageElement.classList.remove('search-highlight'), 2000);
    searchNavigationTimer = undefined;
    return;
  }

  if (attempt < 16) {
    dispatchSearchExpand(result, query);
    searchNavigationTimer = window.setTimeout(() => locateSearchResultWhenReady(result, query, attempt + 1), 140);
    return;
  }

  messageElement.scrollIntoView({ behavior: 'auto', block: 'center', inline: 'nearest' });
  messageElement.classList.add('search-highlight');
  window.setTimeout(() => messageElement.classList.remove('search-highlight'), 2000);
  searchNavigationTimer = undefined;
}

export function SearchBar({ className = '' }: { className?: string }) {
  const {
    searchQuery,
    searchLoading,
    searchScopes,
    setSearchPanelOpen,
    setSearchQuery,
    setSearchLoading,
    setSearchResults,
    clearSearchResults,
  } = useUIStore();
  const { t } = useI18n();

  useEffect(() => {
    const query = searchQuery.trim();
    if (!query) {
      setSearchLoading(false);
      clearSearchResults();
      return;
    }

    const timer = setTimeout(async () => {
      setSearchLoading(true);
      try {
        const results = await invoke<SearchResult[]>('search_messages', { query, scopes: searchScopes });
        setSearchResults(results);
      } catch (error) {
        console.error('Search failed:', error);
        setSearchResults([]);
      } finally {
        setSearchLoading(false);
      }
    }, 300);

    return () => clearTimeout(timer);
  }, [searchQuery, searchScopes, clearSearchResults, setSearchLoading, setSearchResults]);

  return (
    <div className={`titlebar-search relative ${className}`} data-titlebar-no-drag="true">
      <Search className="absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2" style={{ color: 'var(--color-text-secondary)' }} />
      <input
        type="text"
        data-titlebar-search-input="true"
        value={searchQuery}
        onFocus={() => setSearchPanelOpen(true)}
        onChange={(event) => {
          setSearchPanelOpen(true);
          setSearchQuery(event.target.value);
        }}
        onPointerDown={(event) => event.stopPropagation()}
        onDoubleClick={(event) => event.stopPropagation()}
        placeholder={`${t('search.placeholder')} · ${t('search.advancedSyntax')}`}
        className="h-8 w-full rounded-md border pl-8 pr-8 text-[12.5px] focus:outline-none"
        style={{
          backgroundColor: 'var(--color-bg-input)',
          borderColor: 'var(--color-border)',
          color: 'var(--color-text-primary)',
        }}
      />
      {searchQuery && !searchLoading && (
        <button
          type="button"
          onClick={() => {
            setSearchQuery('');
            setSearchPanelOpen(false);
            clearSearchResults();
          }}
          className="absolute right-2 top-1/2 -translate-y-1/2"
          style={{ color: 'var(--color-text-secondary)' }}
          title={t('search.clear')}
        >
          <X className="h-4 w-4" />
        </button>
      )}
      {searchLoading && (
        <Loader2 className="absolute right-2 top-1/2 h-4 w-4 -translate-y-1/2 animate-spin" style={{ color: 'var(--color-accent)' }} />
      )}
    </div>
  );
}

export function SearchResultsPanel() {
  const {
    searchPanelOpen,
    searchQuery,
    searchLoading,
    searchResults,
    searchScopes,
    searchSortMode,
    setSearchScopes,
    setSearchSortMode,
  } = useUIStore();

  const { t } = useI18n();
  const hasQuery = searchQuery.trim().length > 0;
  const resultGroups = useMemo(() => groupSearchResults(searchResults, searchSortMode), [searchResults, searchSortMode]);
  const [expandedSessionIds, setExpandedSessionIds] = useState<Set<string>>(new Set());
  const [expandedResultKeys, setExpandedResultKeys] = useState<Set<string>>(new Set());
  const [scopeDropdownOpen, setScopeDropdownOpen] = useState(false);

  useEffect(() => {
    if (!hasQuery || resultGroups.length === 0) {
      setExpandedSessionIds(new Set());
      setExpandedResultKeys(new Set());
      return;
    }

    if (resultGroups.length === 1) {
      setExpandedSessionIds(new Set([resultGroups[0].sessionId]));
      setExpandedResultKeys(new Set());
      return;
    }

    setExpandedSessionIds(new Set());
    setExpandedResultKeys(new Set());
  }, [hasQuery, searchQuery, resultGroups]);

  const toggleSessionGroup = (sessionId: string) => {
    setExpandedSessionIds((current) => {
      const next = new Set(current);
      if (next.has(sessionId)) {
        next.delete(sessionId);
      } else {
        next.add(sessionId);
      }
      return next;
    });
  };

  const toggleSearchScope = (scope: SearchScope) => {
    setSearchScopes(
      searchScopes.includes(scope)
        ? searchScopes.length > 1
          ? searchScopes.filter((item) => item !== scope)
          : searchScopes
        : [...searchScopes, scope],
    );
  };

  const toggleResultGroup = (key: string) => {
    setExpandedResultKeys((current) => {
      const next = new Set(current);
      if (next.has(key)) {
        next.delete(key);
      } else {
        next.add(key);
      }
      return next;
    });
  };

  const scopeSummary = searchScopes.length === SEARCH_SCOPE_OPTIONS.length
    ? t('gui.search.allScopes')
    : SEARCH_SCOPE_OPTIONS.filter((option) => searchScopes.includes(option.value)).map((option) => t(option.label)).join('、');

  const handleResultClick = async (result: SearchResult, mode: KeywordHighlightMode = 'single') => {
    try {
      if (searchNavigationTimer !== undefined) {
        window.clearTimeout(searchNavigationTimer);
        searchNavigationTimer = undefined;
      }
      await usePanelStore.getState().openSession(result.session_id);

      if (!result.message_id) {
        requestAnimationFrame(() => {
          const scrollRoot = document.querySelector('[data-chat-scroll-root]');
          scrollRoot?.scrollTo({ top: 0, behavior: 'smooth' });
        });
        return;
      }

      const highlightTarget = (attempt = 0) => {
        const messageElement = document.querySelector(`[data-message-id="${result.message_id}"]`);
        if (messageElement) {
          if (mode === 'all') {
            dispatchSearchExpand(result, searchQuery);
            searchNavigationTimer = window.setTimeout(() => {
              messageElement.classList.add('search-highlight');
              highlightSearchKeywordInElement(messageElement, searchQuery, result.match_index, mode, true, result.source);
              setTimeout(() => messageElement.classList.remove('search-highlight'), 2000);
              searchNavigationTimer = undefined;
            }, 180);
          } else {
            locateSearchResultWhenReady(result, searchQuery);
          }
          return;
        }
        if (attempt < 10) {
          setTimeout(() => highlightTarget(attempt + 1), 150);
        }
      };
      setTimeout(() => highlightTarget(), 150);
    } catch (error) {
      console.error('Failed to navigate to search result:', error);
    }
  };

  const handleHighlightGroup = async (group: SearchResultGroup) => {
    const messageResults = uniqueMessageResults(group.results);
    if (messageResults.length === 0) {
      await usePanelStore.getState().openSession(group.sessionId);
      return;
    }

    if (searchNavigationTimer !== undefined) {
      window.clearTimeout(searchNavigationTimer);
      searchNavigationTimer = undefined;
    }
    setExpandedSessionIds((current) => new Set(current).add(group.sessionId));
    await usePanelStore.getState().openSession(group.sessionId);

    for (const result of messageResults) {
      dispatchSearchExpand(result, searchQuery);
    }

    searchNavigationTimer = window.setTimeout(() => {
      highlightAllVisibleResults(group.results, searchQuery);
      searchNavigationTimer = undefined;
    }, 160);
  };

  if (!searchPanelOpen && !hasQuery) return null;

  return (
    <div className="flex h-full min-h-0 flex-col px-2 py-2">
      <div className="mb-2 flex items-center justify-between px-1">
        <div className="min-w-0 text-[12px] font-medium" style={{ color: 'var(--color-text-primary)' }}>
          {t('search.resultsTitle')}
        </div>
        <div className="shrink-0 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>
          {searchLoading ? t('search.searching') : t('search.summary', { sessions: resultGroups.length, results: searchResults.length })}
        </div>
      </div>

      <div className="search-options mb-2 grid gap-2 px-1">
        <div className="relative">
          <button
            type="button"
            className="search-option-control w-full"
            onClick={() => setScopeDropdownOpen((open) => !open)}
            aria-expanded={scopeDropdownOpen}
          >
            <span className="min-w-0 truncate">{t('search.scope')}: {scopeSummary}</span>
            <ChevronDown className={`h-3.5 w-3.5 shrink-0 transition-transform ${scopeDropdownOpen ? 'rotate-180' : ''}`} />
          </button>

          {scopeDropdownOpen && (
            <div className="search-scope-popover">
              {SEARCH_SCOPE_OPTIONS.map((option) => (
                <label key={option.value} className="search-scope-option">
                  <input
                    type="checkbox"
                    checked={searchScopes.includes(option.value)}
                    disabled={searchScopes.length === 1 && searchScopes.includes(option.value)}
                    onChange={() => toggleSearchScope(option.value)}
                  />
                  <span>{option.label}</span>
                </label>
              ))}
            </div>
          )}
        </div>

        <select
          value={searchSortMode}
          onChange={(event) => setSearchSortMode(event.target.value as SearchSortMode)}
          className="search-option-control"
          aria-label={t('search.sortLabel')}
        >
          {SEARCH_SORT_OPTIONS.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {searchResults.length > 0 && (
          <div
            className="overflow-hidden rounded-md border"
            style={{
              backgroundColor: 'color-mix(in srgb, var(--color-bg-canvas) 72%, transparent)',
              borderColor: 'var(--color-border)',
            }}
          >
            {resultGroups.map((group) => {
              const expanded = expandedSessionIds.has(group.sessionId);

              return (
                <div
                  key={group.sessionId}
                  className="border-b last:border-b-0"
                  style={{ borderColor: 'var(--color-border)' }}
                >
                  <div className="search-session-group flex min-w-0 items-stretch">
                    <button
                      onClick={() => toggleSessionGroup(group.sessionId)}
                      className="min-w-0 flex-1 px-2.5 py-2 text-left"
                      type="button"
                      aria-expanded={expanded}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="flex min-w-0 items-center gap-1.5 text-[12px] font-medium" style={{ color: 'var(--color-text-primary)' }}>
                          {expanded ? <ChevronDown className="h-3.5 w-3.5 shrink-0" /> : <ChevronRight className="h-3.5 w-3.5 shrink-0" />}
                          <MessageSquare className="h-3.5 w-3.5 shrink-0" />
                          <span className="truncate">{group.sessionTitle}</span>
                        </span>
                        <span className="shrink-0 rounded px-1.5 py-0.5 text-[10px]" style={{ color: 'var(--color-text-secondary)', backgroundColor: 'color-mix(in srgb, var(--color-bg-secondary) 68%, transparent)' }}>
                          {group.results.length} {t('search.matches')}
                        </span>
                      </div>
                      <div className="mt-1 pl-10 text-[10.5px]" style={{ color: 'var(--color-text-secondary)' }}>
                        {t('search.latestMatch')} {new Date(group.latestTimestamp).toLocaleDateString(currentLocale())}
                        {group.workingDirectory ? ` · ${group.workingDirectory}` : ''}
                      </div>
                    </button>
                    <button
                      type="button"
                      className="search-result-jump my-2 mr-2 shrink-0 rounded px-2 text-[11px]"
                      onClick={() => handleHighlightGroup(group)}
                      title={t('search.highlightAll')}
                    >
                      {t('search.highlightAll')}
                    </button>
                  </div>

                  {expanded && (
                    <div
                      className="border-t"
                      style={{ borderColor: 'color-mix(in srgb, var(--color-border) 72%, transparent)' }}
                    >
                      {group.results.map((result, index) => {
                        const resultKey = searchResultKey(result, index);
                        const resultExpanded = expandedResultKeys.has(resultKey);

                        return (
                          <div
                            key={resultKey}
                            className="search-result-subgroup border-b last:border-b-0"
                            style={{ borderColor: 'color-mix(in srgb, var(--color-border) 72%, transparent)' }}
                          >
                            <div className="flex min-w-0 items-stretch">
                              <button
                                onClick={() => toggleResultGroup(resultKey)}
                                className="search-result-header min-w-0 flex-1 py-2 pl-8 pr-2 text-left"
                                type="button"
                                aria-expanded={resultExpanded}
                              >
                                <div className="flex min-w-0 items-center gap-1.5">
                                  {resultExpanded ? (
                                    <ChevronDown className="h-3.5 w-3.5 shrink-0" />
                                  ) : (
                                    <ChevronRight className="h-3.5 w-3.5 shrink-0" />
                                  )}
                                  <span className="min-w-0 truncate text-[11.5px] font-medium" style={{ color: 'var(--color-text-primary)' }}>
                                    {t('search.resultItem', { index: index + 1 })}
                                  </span>
                                  <span
                                    className="shrink-0 rounded px-1.5 py-0.5 text-[10px]"
                                    style={{
                                      color: 'var(--color-accent)',
                                      backgroundColor: 'color-mix(in srgb, var(--color-accent) 10%, transparent)',
                                    }}
                                  >
                                    {getResultSourceLabel(result)}
                                  </span>
                                  <span
                                    className="shrink-0 rounded px-1.5 py-0.5 text-[10px]"
                                    style={{
                                      color: 'var(--color-text-secondary)',
                                      backgroundColor: 'color-mix(in srgb, var(--color-bg-secondary) 68%, transparent)',
                                    }}
                                  >
                                    {t('search.matchIndex', { index: result.match_index + 1 })}
                                  </span>
                                </div>
                                <div className="mt-1 truncate text-[10.5px]" style={{ color: 'var(--color-text-secondary)' }}>
                                  {new Date(result.timestamp).toLocaleString(currentLocale())}
                                </div>
                              </button>
                              <button
                                type="button"
                                className="search-result-jump my-1.5 mr-2 shrink-0 rounded px-2 text-[11px]"
                                onClick={() => handleResultClick(result)}
                                title={t('search.jumpToMatch')}
                              >
{t('search.jump')}
                              </button>
                            </div>

                            {resultExpanded && (
                              <button
                                type="button"
                                className="search-result-preview w-full px-8 pb-2 pt-0 text-left"
                                onClick={() => handleResultClick(result)}
                                title={t('search.jumpToMatch')}
                              >
                                <div className="truncate-3 text-[11px] leading-4" style={{ color: 'var(--color-text-secondary)' }}>
                                  {result.content_preview}
                                </div>
                              </button>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {!hasQuery && (
          <div className="rounded-md px-3 py-8 text-center text-sm" style={{ color: 'var(--color-text-secondary)' }}>
            {t('gui.search.placeholder')}
          </div>
        )}

        {hasQuery && !searchLoading && searchResults.length === 0 && (
          <div className="rounded-md px-3 py-8 text-center text-sm" style={{ color: 'var(--color-text-secondary)' }}>
            {t('search.noResults')}
          </div>
        )}
      </div>
    </div>
  );
}
