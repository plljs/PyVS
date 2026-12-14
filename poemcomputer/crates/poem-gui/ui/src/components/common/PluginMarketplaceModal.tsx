import { PluginRecoveryNotice, type PluginRecoveryReport } from '../plugins/PluginRecoveryNotice';
import { PluginRepairReview } from '../plugins/PluginRepairReview';
import { currentLocale } from '../../i18n';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { hasOpenablePage, openPluginPage } from '../../utils/pluginNavigation';
import { PluginIcon as ExtensionIcon } from './PluginIcon';
import { PluginWorkspaceScope, releaseOwnedPluginRequest, type PluginWorkspaceToken } from '../../utils/pluginWorkspaceScope';
import './PluginMarketplaceModal.css';
import { MarketplaceVersionPicker } from './MarketplaceVersionPicker';
import { SettingsFieldHelp } from '../settings/SettingsFieldHelp';
import { loadPluginCatalog, toggleExtension, type InstalledExtension, type PluginKind, type ExtensionOrigin } from '../../utils/pluginCatalog';
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  ArrowLeft,
  AlertTriangle,
  Boxes,
  CalendarDays,
  ChevronLeft,
  ChevronRight,
  Download,
  ExternalLink,
  History,
  LockKeyhole,
  Loader2,
  MessageSquareText,
  Package,
  PackageCheck,
  Plus,
  Puzzle,
  Search,
  ShieldCheck,
  Star,
  Tags,
  ToggleLeft,
  ToggleRight,
  TrendingUp,
  X,
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { useConfigStore, effectiveSettingsWorkspace } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';
import { useI18n } from '../../i18n';

type MarketplaceTab = 'installed' | 'marketplace';
type SortMode = 'relevance' | 'rating' | 'updated' | 'downloads' | 'name';
const isPvixSource = (value: string) => value.trim().toLowerCase().endsWith('.pvix');

interface MarketplaceItem {
  id: string;
  slug: string;
  name: string;
  summary: string;
  /** API uses the JSON field `type` (skill/mcp/plugin). */
  type: PluginKind;
  icon_url?: string;
  publisher: MarketplacePublisher;
  latest_version: string;
  downloads: number;
  tags: string[];
  rating: number;
  review_count: number;
  created_at: string;
  updated_at: string;
  featured: boolean;
  installed: boolean;
  /** 本地已安装版本（后端按工作区计算）。 */
  installed_version?: string;
  /** 市场最新版本是否高于本地已安装版本。 */
  update_available?: boolean;
  compatible: boolean;
}

interface MarketplacePublisher {
  id: string;
  name: string;
  verified: boolean;
  avatar_url?: string;
}

interface MarketplacePagination {
  page: number;
  page_size: number;
  total: number;
  total_pages: number;
}

interface MarketplaceListResponse {
  items: MarketplaceItem[];
  pagination: MarketplacePagination;
}

interface MarketplaceConfig {
  base_url?: string;
  configured: boolean;
  public_key_configured: boolean;
  public_key_fingerprints: string[];
  platform: string;
  arch: string;
  app_version: string;
}

interface MarketplaceCompatibility {
  minimum_app_version?: string;
  maximum_app_version?: string;
  platforms: string[];
  architectures: string[];
  compatible: boolean;
  reason?: string;
}

interface MarketplacePermission {
  name: string;
  description: string;
  risk: string;
  required: boolean;
}

interface MarketplaceCapabilities {
  skills: string[];
  mcp_servers: string[];
  tools: string[];
  hooks: string[];
}

interface MarketplaceReview {
  id: string;
  author: { id?: string; name: string; avatar_url?: string };
  rating: number;
  content: string;
  created_at: string;
}

interface MarketplaceChangelog {
  version: string;
  published_at: string;
  content: string;
  breaking?: boolean;
  prerelease?: boolean;
}

interface MarketplaceDetail extends MarketplaceItem {
  uuid?: string;
  description: string;
  banner_url?: string;
  homepage_url?: string;
  repository_url?: string;
  license?: string;
  rating_distribution: Record<string, number>;
  compatibility: MarketplaceCompatibility;
  permissions: MarketplacePermission[];
  capabilities: MarketplaceCapabilities;
  changelog: MarketplaceChangelog[];
  reviews: MarketplaceReview[];
}

interface MarketplaceRating {
  id: string;
  rating: number;
  review_md: string;
  created_at: string;
  updated_at?: string;
  user_id?: string;
  display_name?: string;
  avatar_url?: string;
}

interface MarketplaceComment {
  id: string;
  content?: string;
  review_md?: string;
  created_at: string;
  updated_at?: string;
  user_id?: string;
  display_name?: string;
  avatar_url?: string;
  author?: { id?: string; name?: string; display_name?: string; avatar_url?: string };
  rating?: number;
}

interface MarketplaceVersion {
  id: string;
  plugin_id: string;
  version: string;
  changelog_md: string;
  prerelease: boolean;
  release_status: string;
  published_at?: string;
}

type DownloadVersion = (item: MarketplaceItem, release?: MarketplaceVersion, allowDowngrade?: boolean) => void;

type SelectedExtension =
  | { source: 'installed'; item: InstalledExtension }
  | { source: 'marketplace'; item: MarketplaceItem };

const kindTone = (kind: PluginKind) => {
  if (kind === 'skill') return '#16a36a';
  if (kind === 'mcp') return '#1685d1';
  return '#c27a13';
};

export function PluginMarketplaceModal({ onClose }: { onClose: () => void }) {
  useLocaleRefresh();
  const { t } = useI18n();
  const { config } = useConfigStore();
  const workspace = config?.working_directory || '';
  const workspaceContext = JSON.stringify([workspace, config?.plugin_marketplace_url || '']);
  const workspaceScope = useRef(new PluginWorkspaceScope(workspaceContext));
  workspaceScope.current.sync(workspaceContext);
  const isCurrentScope = (token: PluginWorkspaceToken) => {
    const live = useConfigStore.getState().config;
    return workspaceScope.current.isCurrent(token, JSON.stringify([live?.working_directory || '', live?.plugin_marketplace_url || '']));
  };
  useEffect(() => { workspaceScope.current.mount(); return () => workspaceScope.current.unmount(); }, []);
  const { addToast } = useUIStore();
  const [tab, setTab] = useState<MarketplaceTab>('marketplace');
  const [kind, setKind] = useState<'all' | PluginKind>('all');
  const [origin, setOrigin] = useState<'all' | ExtensionOrigin>('all');
  const [status, setStatus] = useState<'all' | 'enabled' | 'disabled'>('all');
  const [feature, setFeature] = useState('all');
  const [sortMode, setSortMode] = useState<SortMode>('relevance');
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState<SelectedExtension | null>(null);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const [installed, setInstalled] = useState<InstalledExtension[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [recovery, setRecovery] = useState<PluginRecoveryReport | null>(null);
  const [recovering, setRecovering] = useState(false);
  const recoverTransactions = async (preserveCurrentSetting = false) => {
    if (recovering) return;
    const scope = workspaceScope.current.capture();
    setRecovering(true);
    try {
      await invoke<number>('recover_plugin_transactions', {preserveCurrentSetting});
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if (isCurrentScope(scope)) addToast({type:'success',message:t('plugins.recovery.succeeded')});
    } catch (error) { if (isCurrentScope(scope)) addToast({type:'error',message:formatInvokeError(error)}); }
    finally {if (isCurrentScope(scope)) {setRecovering(false); await loadInstalled(scope);}}
  };
  const copyRecovery = async () => {
    if (!recovery) return;
    try {
      await navigator.clipboard.writeText(JSON.stringify(recovery,null,2));
      addToast({type:'success',message:t('plugins.recovery.copied')});
    } catch (error) {addToast({type:'error',message:formatInvokeError(error)});}
  };
  const [togglingIds, setTogglingIds] = useState<Set<string>>(() => new Set());
  const [marketplaceConfig, setMarketplaceConfig] = useState<MarketplaceConfig | null>(null);
  const [marketplaceItems, setMarketplaceItems] = useState<MarketplaceItem[]>([]);
  const [marketplacePagination, setMarketplacePagination] = useState<MarketplacePagination>({ page: 1, page_size: 20, total: 0, total_pages: 0 });
  const [marketplacePage, setMarketplacePage] = useState(1);
  const [marketplaceRevision, setMarketplaceRevision] = useState(0);
  const [marketplaceLoading, setMarketplaceLoading] = useState(false);
  const marketplaceListContext=JSON.stringify([tab,workspaceContext,marketplaceConfig?.base_url,marketplaceConfig?.configured,marketplaceRevision,query.trim(),kind,feature,sortMode,marketplacePage,config?.language||'zh-CN']);
  const marketplaceListContextRef=useRef(marketplaceListContext); marketplaceListContextRef.current=marketplaceListContext;
  const [loadedMarketplaceListContext,setLoadedMarketplaceListContext]=useState<string|null>(null);
  const [settledMarketplaceListContext,setSettledMarketplaceListContext]=useState<string|null>(null);
  const listVisible=loadedMarketplaceListContext===marketplaceListContext;
  const listLoading=tab==='marketplace'&&Boolean(marketplaceConfig?.configured)&&(marketplaceLoading||settledMarketplaceListContext!==marketplaceListContext);

  const [marketplaceError, setMarketplaceError] = useState<string | null>(null);
  const [selectedDetail, setSelectedDetail] = useState<MarketplaceDetail | null>(null);
  const [selectedVersions, setSelectedVersions] = useState<MarketplaceVersion[]>([]);
  const [selectedRatings, setSelectedRatings] = useState<MarketplaceRating[]>([]);
  const [selectedComments, setSelectedComments] = useState<MarketplaceComment[]>([]);
  const [detailLoading, setDetailLoading] = useState(false);
  const detailContext=JSON.stringify([selected?.source,selected?.item.id,config?.language||'zh-CN',workspaceContext,marketplaceConfig?.base_url,marketplaceRevision]);
  const detailContextRef=useRef(detailContext); detailContextRef.current=detailContext;
  const [loadedDetailContext,setLoadedDetailContext]=useState<string|null>(null);
  const detailVisible=loadedDetailContext===detailContext;
  const [settledDetailContext,setSettledDetailContext]=useState<string|null>(null);

  const [installingIds, setInstallingIds] = useState<Set<string>>(() => new Set());
  const installationRequests = useRef(new Map<string, string>());
  const cancellationRequests = useRef(new Map<string, string>());
  const [cancellingIds, setCancellingIds] = useState<Set<string>>(() => new Set());
  const cancelDownload = async (id: string) => {
    const installationId = installationRequests.current.get(id);
    if (!installationId || cancellationRequests.current.has(id)) return;
    const scope = workspaceScope.current.capture();
    cancellationRequests.current.set(id, installationId);
    setCancellingIds(current => new Set(current).add(id));
    try {
      const accepted = await invoke<boolean>('cancel_marketplace_install', { installationId });
      if (isCurrentScope(scope) && installationRequests.current.get(id) === installationId && !accepted) addToast({type: 'info', message: t('plugins.marketplace.commitInProgress')});
    } catch (error) {
      if (isCurrentScope(scope) && installationRequests.current.get(id) === installationId) addToast({type: 'error', message: formatInvokeError(error)});
    } finally {
      if (releaseOwnedPluginRequest(cancellationRequests.current, id, installationId) && isCurrentScope(scope)) setCancellingIds(current => {const next = new Set(current); next.delete(id); return next;});
    }
  };

  const [skillContent,setSkillContent]=useState<{owner:SelectedExtension;scope:PluginWorkspaceToken;content:string}|null>(null);
  const skillLoadGeneration=useRef(0);
  const skillText=skillContent&&skillContent.owner===selected&&isCurrentScope(skillContent.scope)?skillContent.content:'';
  useEffect(()=>setSkillContent(null),[selected, workspaceContext]);
  const [section, setSection] = useState<'installed' | 'discover'>('discover');
  const [localOpen, setLocalOpen] = useState(false);
  const dialogRef = useRef<HTMLElement>(null);
  const loadGeneration = useRef(0);
  const [localSource, setLocalSource] = useState('');
  const [localBusy, setLocalBusy] = useState(false);
  const localRequests = useRef(new Map<string, string>());
  const toggleRequests = useRef(new Map<string, string>());
  const [localReport, setLocalReport] = useState('');
  const [repairScope, setRepairScope] = useState<PluginWorkspaceToken | null>(null);

  const previewRecovery = () => {
    if (localBusy || localRequests.current.has('local') || recovering) return;
    setRepairScope(workspaceScope.current.capture());
  };

  const selectLocal = async () => {
    if (localBusy || localRequests.current.has('local')) return;
    const requestId = crypto.randomUUID();
    localRequests.current.set('local', requestId);
    const scope = workspaceScope.current.capture();
    setLocalBusy(true);
    try {
      const source = await invoke<string | null>('select_plugin_source', { directory: false, kind: 'plugin' });
      if (source && isCurrentScope(scope)) {
        if (!isPvixSource(source)) { setLocalSource(''); setLocalReport(t('plugins.local.invalidPackage')); return; }
        setLocalSource(source); setLocalReport('');
      }
    } catch (error) { if (isCurrentScope(scope)) setLocalReport(formatInvokeError(error)); }
    finally { if (releaseOwnedPluginRequest(localRequests.current, 'local', requestId) && isCurrentScope(scope)) setLocalBusy(false); }
  };

  const manageLocal = async () => {
    if (localBusy || localRequests.current.has('local') || !isPvixSource(localSource)) return;
    const requestId = crypto.randomUUID();
    localRequests.current.set('local', requestId);
    setLocalBusy(true);
    const scope = workspaceScope.current.capture();
    try {
      await invoke<string>('manage_plugin', { action: 'install', source: localSource.trim(), pluginId: null, data: null });
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if (!isCurrentScope(scope)) return;
      setLocalReport('');
      const fileName=localSource.trim().split(/[\\/]/).pop()||localSource.trim();
      addToast({type:'success',message:t('plugins.marketplace.installSucceeded',{name:fileName})});
      setLocalSource('');
      void loadInstalled(scope);
    } catch (error) {
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if (isCurrentScope(scope)) setLocalReport(formatInvokeError(error));
    } finally { if (releaseOwnedPluginRequest(localRequests.current, 'local', requestId) && isCurrentScope(scope)) setLocalBusy(false); }
  };

  const loadInstalled = async (scope = workspaceScope.current.capture()) => {
    if (!isCurrentScope(scope)) return;
    const generation = ++loadGeneration.current;
    const current = () => isCurrentScope(scope) && generation === loadGeneration.current;
    setLoadError(null);
    setLoading(true);
    try {
      const catalog = await loadPluginCatalog();
      if (!current()) return;
      setInstalled(catalog.items);
      setSelected((current) => {
        if (current?.source !== 'installed') return current;
        const item = catalog.items.find((item) => item.id === current.item.id && item.kind === current.item.kind);
        return item ? { source: 'installed', item } : null;
      });
      if (catalog.diagnostics.length) setLoadError(catalog.diagnostics.join('\n'));
    } catch (error) {
      if (current()) setLoadError(formatInvokeError(error));
    } finally {
      if (!current()) return;
      try {
        const report = await invoke<PluginRecoveryReport>('inspect_plugin_recovery');
        if (current()) setRecovery(report);
      } catch { if (current()) setRecovery(null); }
      if (current()) setLoading(false);
    }
  };

  useEffect(() => {
    let active = true;
    const scope = workspaceScope.current.capture();
    const current = () => active && isCurrentScope(scope);
    // Requests continue in their original host context. Detach only their UI
    // ownership so an older finally cannot clear this workspace's replacement.
    installationRequests.current.clear();
    cancellationRequests.current.clear();
    localRequests.current.clear(); toggleRequests.current.clear();
    setInstallingIds(new Set()); setCancellingIds(new Set()); setTogglingIds(new Set());
    setInstalled([]); setSelected(null); setRecovery(null); setMarketplaceConfig(null);
    setMarketplaceItems([]); setMarketplaceError(null); setMarketplaceLoading(false);
    setSelectedDetail(null); setSelectedVersions([]); setSelectedRatings([]); setSelectedComments([]); setDetailLoading(false);
    setLocalReport(''); setLocalBusy(false); setRecovering(false);
    setRepairScope(null);
    const refresh = () => { if (!current()) return; void loadInstalled(scope); setMarketplaceRevision(value => value + 1); };
    window.addEventListener('poem-plugin-catalog-changed', refresh);
    void loadInstalled(scope);
    void invoke<MarketplaceConfig>('get_plugin_marketplace_config')
      .then((value) => { if (current()) setMarketplaceConfig(value); })
      .catch((error) => { if (current()) setMarketplaceError(formatInvokeError(error)); });
    return () => { active = false; ++loadGeneration.current; window.removeEventListener('poem-plugin-catalog-changed', refresh); };
  }, [workspaceContext]);

  // 应用语言变了：已安装插件的名称和说明由后端按语言挑选（插件自带的多语言文案），窗口开着时要重新取一次。
  // 只刷新列表，不重置上面那个按工作区重建全部状态的 effect。
  const languageSeen = useRef(config?.language);
  useEffect(() => {
    if (languageSeen.current === config?.language) return;
    languageSeen.current = config?.language;
    void loadInstalled();
  }, [config?.language]);

  const normalizedQuery = query.trim().toLowerCase();
  const availableFeatures = useMemo(() => {
    const tags = tab === 'installed'
      ? installed.flatMap((item) => item.tags)
      : marketplaceItems.flatMap((item) => item.tags);
    return [...new Set(tags.map((tag) => tag.trim().toLowerCase()).filter(Boolean))].sort();
  }, [installed, marketplaceItems, tab]);

  useEffect(() => {
    if (feature !== 'all' && !availableFeatures.includes(feature)) {
      setFeature('all');
    }
  }, [availableFeatures, feature]);
  const matchesInstalled = (item: InstalledExtension) => {
    const matchesKind = kind === 'all' || (item.categories || [item.kind]).includes(kind);
    const matchesOrigin = origin === 'all' || (origin === 'builtin' ? item.origin === 'builtin' || item.origin === 'bundled' : item.origin === origin);
    const matchesFeature = feature === 'all' || item.tags?.some((tag) => tag.toLowerCase() === feature);
    const haystack = [item.id, item.name, item.description, item.kind, item.source, item.detail, ...(item.tags || []), ...item.children.flatMap((child) => [child.name, child.description])].join(' ').toLowerCase();
    return matchesKind && matchesOrigin && matchesFeature && (!normalizedQuery || normalizedQuery.split(/\s+/).every((word) => haystack.includes(word)));
  };
  const visibleInstalled = useMemo(() => {
    const result = installed.filter((item) => matchesInstalled(item) && (status === 'all' || (status === 'enabled' ? item.enabled : !item.enabled)));
    return result.sort((left, right) => left.name.localeCompare(right.name));
  }, [installed, kind, origin, status, feature, normalizedQuery]);
  const visibleMarketplace = listVisible?marketplaceItems:[];
  const visibleMarketplacePagination=listVisible?marketplacePagination:{page:marketplacePage,page_size:20,total:0,total_pages:0};

  // 打开市场时先同步一次服务器的吊销列表（被吊销的密钥/包在验签时会被拒绝）。失败（离线等）静默忽略：
  // 已同步过的吊销仍然生效，安装前还会再同步一次。
  useEffect(() => {
    if (tab !== 'marketplace' || !marketplaceConfig?.configured) return;
    void invoke('sync_marketplace_revocations').catch(() => undefined);
  }, [tab, marketplaceConfig?.base_url, marketplaceConfig?.configured]);

  useEffect(() => {
    if (tab !== 'marketplace' || !marketplaceConfig?.configured) { setMarketplaceLoading(false); return; }
    let active = true;
    const scope = workspaceScope.current.capture();
    const requestedContext=marketplaceListContext;
    const current = () => active && isCurrentScope(scope)&&marketplaceListContextRef.current===requestedContext;
    const timer = window.setTimeout(() => {
      setMarketplaceLoading(true);
      setMarketplaceError(null);
      void invoke<MarketplaceListResponse>('list_marketplace_plugins', {
        query: {
          query: query.trim() || null,
          type: kind === 'all' ? null : kind,
          tag: feature === 'all' ? null : feature,
          sort: sortMode,
          page: marketplacePage,
          page_size: 20,
          locale: config?.language || 'zh-CN',
          include_prerelease: false,
        },
      }).then((result) => {
        if (!current()) return;
        setLoadedMarketplaceListContext(requestedContext);
        setMarketplaceItems(result.items || []);
        setMarketplacePagination(result.pagination);
        setSelected(selected => {
          if (selected?.source !== 'marketplace') return selected;
          const item = result.items?.find(item => item.id === selected.item.id);
          return item ? { source: 'marketplace', item } : selected;
        });
      }).catch((error) => {
        if (!current()) return;
        setMarketplaceItems([]);
        setMarketplaceError(formatInvokeError(error));
      }).finally(() => { if (current()) {setSettledMarketplaceListContext(requestedContext);setMarketplaceLoading(false);} });
    }, 250);
    return () => { active = false; window.clearTimeout(timer); };
  }, [marketplaceListContext]);

  useEffect(() => {
    setMarketplacePage(1);
  }, [query, kind, feature, sortMode]);

  useEffect(() => {
    if (selected?.source !== 'marketplace') {
      setSelectedDetail(null);
      setSelectedVersions([]);
      setSelectedRatings([]);
      setSelectedComments([]);
      setDetailLoading(false);
      return;
    }
    let active = true;
    const requestedContext=detailContext;
    const requestedId=selected.item.id;
    const scope = workspaceScope.current.capture();
    const current = () => active && isCurrentScope(scope) && detailContextRef.current===requestedContext;
    setLoadedDetailContext(null);
    setSelectedDetail(null);
    setSelectedVersions([]);
    setSelectedRatings([]);
    setSelectedComments([]);
    setDetailLoading(true);
    setMarketplaceError(null);
    const queryArgs = { locale: config?.language || 'zh-CN', include_prerelease: false };
    const ratingsPromise = invoke<MarketplaceRating[]>('list_marketplace_plugin_ratings', { pluginId: selected.item.id }).catch(() => []);
    const commentsPromise = invoke<MarketplaceComment[]>('list_marketplace_plugin_comments', { pluginId: selected.item.id }).catch(() => []);
    void Promise.all([
      invoke<MarketplaceDetail>('get_marketplace_plugin', { pluginId: selected.item.id, query: queryArgs }),
      invoke<MarketplaceVersion[]>('list_marketplace_plugin_versions', { pluginId: selected.item.id }).catch(() => []),
      ratingsPromise,
      commentsPromise,
    ]).then(([detail, versions, ratings, comments]) => {
      if (!current()) return;
      if(detail.id!==requestedId)throw new Error('Marketplace detail identity does not match the selected plugin');
      setLoadedDetailContext(requestedContext);
      setSelectedDetail(detail);
      setSelected(selected => selected?.source === 'marketplace' && selected.item.id === detail.id ? { source: 'marketplace', item: detail } : selected);
      setSelectedVersions(versions || []);
      setSelectedRatings(ratings || []);
      setSelectedComments(comments || []);
    }).catch((error) => { if (current()) setMarketplaceError(formatInvokeError(error)); }).finally(() => { if (current()) {setSettledDetailContext(requestedContext);setDetailLoading(false);} });
    return () => { active = false; };
  }, [detailContext]);

  const reloadReviews = async () => {
    if (selected?.source !== 'marketplace') return;
    const id = selected.item.id;
    const [ratings, comments] = await Promise.all([
      invoke<MarketplaceRating[]>('list_marketplace_plugin_ratings', { pluginId: id }).catch(() => []),
      invoke<MarketplaceComment[]>('list_marketplace_plugin_comments', { pluginId: id }).catch(() => []),
    ]);
    setSelectedRatings(ratings || []);
    setSelectedComments(comments || []);
  };

  const handleDownload = async (item: MarketplaceItem, release?: MarketplaceVersion, allowDowngrade = false) => {
    if (!marketplaceConfig?.configured) {
      addToast({ type: 'info', message: t('plugins.marketplace.sourceUnavailable') });
      return;
    }
    if (!marketplaceConfig.public_key_configured) {
      addToast({ type: 'warning', message: t('plugins.marketplace.publicKeyRequired') });
      return;
    }
    if (!item.compatible && !release) {
      addToast({ type: 'warning', message: t('plugins.marketplace.incompatible') });
      return;
    }
    if (installationRequests.current.has(item.id)) return;
    const installationId = crypto.randomUUID();
    const scope = workspaceScope.current.capture();
    if (!isCurrentScope(scope)) return;
    const expectedWorkspace = effectiveSettingsWorkspace() || config?.working_directory || '';
    installationRequests.current.set(item.id, installationId);
    setInstallingIds((current) => new Set(current).add(item.id));
    try {
      await invoke('install_marketplace_plugin', {
        pluginId: item.id,
        expectedWorkspace,
        expectedMarketplaceUrl: marketplaceConfig.base_url,
        expectedPublicKeyFingerprints: marketplaceConfig.public_key_fingerprints,
        allowDowngrade,
        request: { version: release?.version || item.latest_version, include_prerelease: release?.prerelease || false, installation_id: installationId },
      });
      // Notify other mounted views even when this modal/workspace has gone away.
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if (!isCurrentScope(scope) || installationRequests.current.get(item.id) !== installationId) return;
      addToast({ type: 'success', message: t('plugins.marketplace.installSucceeded', { name: item.name }) });
      // The catalog event refreshes installed inventory, the complete current
      // marketplace page and selected detail, including auto-installed deps.
    } catch (error) {
      const message = formatInvokeError(error);
      // An interrupted operation may require recovery; rediscover actual state.
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if (!isCurrentScope(scope) || installationRequests.current.get(item.id) !== installationId) return;
      addToast({ type: message.includes('cancelled') ? 'info' : 'error', message: message.includes('cancelled') ? t('plugins.marketplace.installCancelled') : t('plugins.marketplace.installFailed', { error: message }) });
    } finally {
      if (releaseOwnedPluginRequest(installationRequests.current, item.id, installationId) && isCurrentScope(scope)) setInstallingIds((current) => {
        const next = new Set(current);
        next.delete(item.id);
        return next;
      });
    }
  };

  const handleToggle = async (item: InstalledExtension) => {
    if (!item.toggleSupported && (item.origin === 'builtin' || item.origin === 'bundled')) {
      addToast({ type: 'info', message: t('plugins.marketplace.bundledCannotDisable') });
      return;
    }
    if (!item.toggleSupported || !item.runtimeId) {
      addToast({ type: 'info', message: t('plugins.marketplace.toggleUnavailable') });
      return;
    }
    const toggleKey = `${item.kind}:${item.id}`;
    const scope = workspaceScope.current.capture();
    if (toggleRequests.current.has(toggleKey)) return;
    const requestId = crypto.randomUUID();
    toggleRequests.current.set(toggleKey, requestId);
    setTogglingIds((current) => new Set(current).add(toggleKey));
    let committed=false;
    try {
      await toggleExtension(item);
      committed=true;
      if (!isCurrentScope(scope)) return;
      try {await useConfigStore.getState().loadConfig();}
      catch(error){if(isCurrentScope(scope))addToast({type:'info',message:t('plugins.marketplace.committedRefreshFailed',{error:formatInvokeError(error)})});}
      if (!isCurrentScope(scope)) return;
      addToast({
        type: 'success',
        message: t(item.enabled ? 'plugins.marketplace.disabled' : 'plugins.marketplace.enabled', { name: item.name }),
      });
      setSelected((current) => current?.source === 'installed' && current.item.id === item.id && current.item.kind === item.kind
        ? { source: 'installed', item: { ...current.item, enabled: !item.enabled } }
        : current);
      await loadInstalled(scope);
    } catch (error) {
      if (isCurrentScope(scope)) addToast({ type: committed?'info':'error', message: t(committed?'plugins.marketplace.committedRefreshFailed':'plugins.marketplace.toggleFailed', { error: formatInvokeError(error) }) });
    } finally {
      if (releaseOwnedPluginRequest(toggleRequests.current, toggleKey, requestId) && isCurrentScope(scope)) setTogglingIds((current) => {
        const next = new Set(current);
        next.delete(toggleKey);
        return next;
      });
    }
  };

  const loadSkill = async (item: InstalledExtension) => {
    const owner=selectedRef.current;
    if(item.kind!=='skill'||!item.runtimeId||owner?.source!=='installed'||owner.item!==item)return;
    const generation=++skillLoadGeneration.current;
    const scope = workspaceScope.current.capture();
    const current=()=>generation===skillLoadGeneration.current&&isCurrentScope(scope)&&selectedRef.current===owner;
    try {
      const result = await invoke<{content:string}>('load_extension_skill', {skillId:item.runtimeId});
      if (current()) setSkillContent({owner,scope,content:result.content});
    } catch (error) { if (current()) addToast({type:'error',message:formatInvokeError(error)}); }
  };
  const removeComponent = async (item: InstalledExtension) => {
    if (localBusy || localRequests.current.has('local')) return;
    const requestId = crypto.randomUUID();
    localRequests.current.set('local', requestId);
    const scope = workspaceScope.current.capture(); setLocalBusy(true);
    try {
      await invoke('manage_extension_component',{kind:item.kind,id:item.id});
      window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
      if (isCurrentScope(scope)) setSelected(current => current?.source === 'installed' && current.item.id === item.id && current.item.kind === item.kind ? null : current);
    } catch (error) { if (isCurrentScope(scope)) addToast({type:'error',message:formatInvokeError(error)}); }
    finally { if (releaseOwnedPluginRequest(localRequests.current, 'local', requestId) && isCurrentScope(scope)) setLocalBusy(false); }
  };

  const navigate = (value: typeof section) => {
    setLocalOpen(false);
    setSection(value);
    setSelected(null);
    setQuery('');
    setStatus('all');
    setFeature('all');
    setKind('all');
    setOrigin('all');
    setTab(value === 'discover' ? 'marketplace' : 'installed');
  };

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    return () => previous?.focus();
  }, []);

  useEffect(() => {
    if (repairScope) return;
    if (!dialogRef.current?.contains(document.activeElement)) dialogRef.current?.focus();
    const listener = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        if (localOpen) setLocalOpen(false);
        else if (selected) setSelected(null);
        else onClose();
      }
      if (event.key === 'Tab') {
        const nodes = Array.from(dialogRef.current?.querySelectorAll<HTMLElement>('button:not(:disabled), input, select, a[href], [tabindex="0"]') || []).filter((node) => node.getClientRects().length);
        const first = nodes[0], last = nodes[nodes.length - 1];
        if (event.shiftKey && (document.activeElement === first || document.activeElement === dialogRef.current)) { event.preventDefault(); last?.focus(); }
        else if (!event.shiftKey && (document.activeElement === last || document.activeElement === dialogRef.current)) { event.preventDefault(); first?.focus(); }
      }
    };
    document.addEventListener('keydown', listener);
    return () => { document.removeEventListener('keydown', listener); };
  }, [onClose, selected, localOpen, repairScope]);

  const sections = [
    { id: 'discover' as const, icon: Search },
    { id: 'installed' as const, icon: Download },
  ];
  return createPortal(
    <div className="store-overlay modal-overlay" onClick={onClose} onPointerDown={(event) => event.stopPropagation()}>
      {repairScope && <PluginRepairReview key={workspaceContext} isCurrent={() => isCurrentScope(repairScope)} onClose={() => setRepairScope(null)} onCompleted={result => {
        if (isCurrentScope(repairScope)) { if (result.historical) addToast({type:'info',message:t('plugins.repair.historical')}); setRepairScope(null); void loadInstalled(repairScope); }
      }} />}
      <section id="plugin-marketplace-dialog" ref={dialogRef} tabIndex={-1} className="plugin-store" onClick={(event) => event.stopPropagation()} role="dialog" aria-modal={!repairScope} aria-hidden={!!repairScope} inert={!!repairScope} aria-label={t('plugins.store.title')}>
        <aside className="store-sidebar">
          <div className="store-brand"><span><Puzzle size={23} /></span><div>PoemAI<small>{t('plugins.store.title')}</small></div></div>
          <nav aria-label={t('plugins.store.navigation')}>
            {sections.map(({ id, icon: Icon }) => <button type="button" key={id} aria-current={section === id ? 'page' : undefined} onClick={() => navigate(id)}><Icon size={18} /><span>{t(`plugins.store.nav.${id}`)}</span>{id === 'installed' && <small>{installed.length}</small>}</button>)}
          </nav>
          <div className="store-sidebar-note"><ShieldCheck size={20} /><strong>{t('plugins.store.onDemand')}</strong><p>{t('plugins.store.activation')}</p></div>
          <button type="button" className="store-local-trigger" onClick={() => {setSelected(null);setLocalSource('');setLocalReport('');setLocalOpen(true);}} aria-expanded={localOpen}><Plus size={17} />{t('plugins.store.local')}</button>
        </aside>
        <div className="store-main">
          <header className="store-toolbar">
            {(selected||localOpen) && <button type="button" className="store-icon-button" aria-label={t('plugins.marketplace.back')} onClick={() => selected?setSelected(null):setLocalOpen(false)}><ArrowLeft size={19} /></button>}
            {!localOpen&&<div className="store-search"><Search size={18} /><input aria-label={t('plugins.store.search')} placeholder={t('plugins.store.search')} value={query} onChange={(event) => { setQuery(event.target.value); setSelected(null); }} />{query && <button type="button" aria-label={t('plugins.store.clear')} onClick={() => setQuery('')}><X size={15} /></button>}</div>}
            <button type="button" className="store-icon-button" aria-label={t('common.close')} onClick={onClose}><X size={21} /></button>
          </header>
          {!localOpen&&recovery?.pending && <PluginRecoveryNotice report={recovery} working={recovering || localBusy} onRecover={() => void recoverTransactions()} onPreserveSettings={() => void recoverTransactions(true)} onRefresh={() => void loadInstalled()} onCopy={copyRecovery} onPreview={() => void previewRecovery()} />}
          {!localOpen&&installingIds.size > 0 && <section className="store-transfers" aria-label={t('plugins.marketplace.activeDownloads')}>
            {[...installingIds].map(id => <div key={id}><span>{marketplaceItems.find(item => item.id === id)?.name ?? id}</span><button type="button" disabled={cancellingIds.has(id)} onClick={() => void cancelDownload(id)}>{t('common.cancel')}</button></div>)}
          </section>}
          {localOpen?<div className="store-scroll store-local-page"><div className="store-local-form"><h1>{t('plugins.local.title')}</h1><div className="store-local-file"><Package size={18}/><span title={localSource}>{localSource||t('plugins.local.noFile')}</span><button type="button" className="store-pill" disabled={localBusy} onClick={()=>void selectLocal()}>{t('plugins.local.chooseFile')}</button></div><button type="button" className="store-local-install" disabled={localBusy||!isPvixSource(localSource)} onClick={()=>void manageLocal()}>{localBusy?<Loader2 size={16} className="animate-spin"/>:null}{t(localBusy?'plugins.local.installing':'plugins.marketplace.install')}</button>{localReport&&<p role="alert" className="store-notice error">{localReport}</p>}</div></div>:<div className="store-scroll" key={selected ? `${selected.source}:${selected.item.id}` : section}>
            {selected ? <>
              {marketplaceError && selected.source === 'marketplace' && <p className="store-notice error" role="alert">{marketplaceError}</p>}
              {selected.source==='installed'&&<div className="mb-4 flex flex-wrap gap-3">{selected.item.kind==='skill'&&<button className="store-pill" onClick={()=>void loadSkill(selected.item)}>{translateCurrent("ui.text.5f5205c91095")}</button>}{selected.item.origin==='third_party'&&selected.item.toggleSupported&&selected.item.kind!=='plugin'&&<button className="store-pill" disabled={localBusy} onClick={()=>void removeComponent(selected.item)}>{translateCurrent("ui.text.0b0b22b721d0")}</button>}</div>}
              {skillText&&<pre className="mb-4 max-h-80 overflow-auto whitespace-pre-wrap rounded-xl border p-4 text-xs">{skillText}</pre>}
              {selected.source==='installed'&&hasOpenablePage(selected.item)&&<button type="button" className="store-pill mb-4" disabled={!selected.item.enabled} onClick={()=>{openPluginPage(selected.item);onClose();}}>{translateCurrent("ui.text.3af66215dfe9")}</button>}
              <ExtensionDetail selected={selected} marketplaceDetail={detailVisible?selectedDetail:null} versions={detailVisible?selectedVersions:[]} ratings={detailVisible?selectedRatings:[]} comments={detailVisible?selectedComments:[]} onReviewsChanged={reloadReviews} detailLoading={detailLoading||settledDetailContext!==detailContext&&selected.source==='marketplace'} t={t} onToggle={handleToggle} onDownload={handleDownload} toggling={selected.source === 'installed' && togglingIds.has(`${selected.item.kind}:${selected.item.id}`)} installing={selected.source === 'marketplace' && installingIds.has(selected.item.id)} marketplaceReady={Boolean(marketplaceConfig?.configured && marketplaceConfig.public_key_configured)} />

            </> : <>
              <div className="store-heading"><div><span className="store-eyebrow">{translateCurrent('plugins.store.eyebrow')}</span><h1 id="plugin-marketplace-title">{t(`plugins.store.nav.${section}`)}</h1><p>{t(`plugins.store.description.${section}`)}</p></div></div>
              <div className="store-results-bar"><h2>{query ? t('plugins.store.results', { query }) : t('plugins.store.collection')}</h2><div>
                {tab === 'installed' ? <select aria-label={translateCurrent("ui.text.610dff896d4c")} value={status} onChange={(event) => setStatus(event.target.value as typeof status)}><option value="all">{t('plugins.store.status.all')}</option><option value="enabled">{t('plugins.store.status.enabled')}</option><option value="disabled">{t('plugins.store.status.disabled')}</option></select> : <select aria-label={t('plugins.marketplace.sort.label')} value={sortMode} onChange={(event) => setSortMode(event.target.value as SortMode)}>{(['relevance', 'rating', 'updated', 'downloads', 'name'] as const).map((value) => <option key={value} value={value}>{t(`plugins.marketplace.sort.${value}`)}</option>)}</select>}
                <span>{tab === 'installed' ? visibleInstalled.length : visibleMarketplacePagination.total}</span>
              </div></div>
              <div className="store-filters" role="group" aria-label={t('plugins.marketplace.kind.all')}>
                {(['all', 'skill', 'mcp', 'plugin'] as const).map((value) => <button type="button" key={value} className="store-chip" aria-pressed={kind === value} onClick={() => { setKind(value); setSelected(null); }}>{t(`plugins.marketplace.kind.${value}`)}</button>)}
                {availableFeatures.length > 0 && <><span className="store-filter-sep" aria-hidden="true" /><button type="button" className="store-chip" aria-pressed={feature === 'all'} onClick={() => setFeature('all')}>{t('plugins.marketplace.kind.all')}</button>{availableFeatures.slice(0, 12).map((tag) => <button type="button" key={tag} className="store-chip" aria-pressed={feature === tag} onClick={() => setFeature(feature === tag ? 'all' : tag)}>{tag}</button>)}</>}
              </div>
              {tab === 'installed' && loadError && <p className="store-notice error" role="alert">{loadError}<button type="button" onClick={() => void loadInstalled()}>{t('plugins.store.retry')}</button></p>}
              {tab === 'marketplace' && marketplaceError && <p className="store-notice error" role="alert">{marketplaceError}</p>}
              {(tab === 'installed' ? loading : listLoading) ? <div className="store-loading" role="status"><Loader2 className="animate-spin" />{t('plugins.marketplace.loading')}</div> : tab === 'installed' ? <>
                {visibleInstalled.length ? <div className="store-grid">{visibleInstalled.map((item) => <InstalledCard key={`${item.kind}:${item.id}`} item={item} t={t} onToggle={handleToggle} onOpen={() => setSelected({ source: 'installed', item })} toggling={togglingIds.has(`${item.kind}:${item.id}`)} />)}</div> : <EmptyState text={t(query ? 'plugins.store.noResults' : 'plugins.store.empty')} />}
              </> : <>{visibleMarketplace.length ? <div className="store-grid">{visibleMarketplace.map((item) => <MarketplaceCard key={item.id} item={item} t={t} onDownload={handleDownload} onOpen={() => setSelected({ source: 'marketplace', item })} installing={installingIds.has(item.id)} marketplaceReady={Boolean(marketplaceConfig?.configured && marketplaceConfig.public_key_configured)} />)}</div> : <EmptyState text={t(query ? 'plugins.store.noResults' : 'plugins.marketplace.emptyMarketplace')} />}<Pagination page={visibleMarketplacePagination.page} totalPages={visibleMarketplacePagination.total_pages} onChange={setMarketplacePage} t={t} /></>}
            </>}
          </div>}
        </div>
      </section>
    </div>, document.body,
  );
}

type Translate = (key: string, params?: Record<string, string | number>) => string;

function InstalledCard({ item, t, onToggle, onOpen, toggling }: { item: InstalledExtension; t: Translate; onToggle: (item: InstalledExtension) => void; onOpen: () => void; toggling: boolean }) {
  useLocaleRefresh();
  return <article className="store-card">
    <button type="button" className="store-card-open" onClick={onOpen} aria-label={`${t('plugins.marketplace.viewDetails')}: ${item.name}`}>
      <ExtensionIcon kind={item.kind} iconUrl={item.iconUrl} name={item.name} />
      <span className="store-card-copy"><strong>{item.name}</strong><span>{item.description || t(`plugins.marketplace.kind.${item.kind}`)}</span><small>{t(`plugins.marketplace.kind.${item.kind}`)} · {t(`plugins.marketplace.origin.${item.origin}`)}{item.version ? ` · v${item.version}` : ''}</small></span>
    </button>
    <div className="store-card-footer"><span className={item.enabled && item.status !== 'incompatible' ? 'store-enabled' : ''} style={item.status === 'incompatible' ? { color: 'var(--color-danger)' } : undefined}>{t(item.status === 'incompatible' ? 'plugins.marketplace.incompatible' : item.enabled ? 'plugins.store.status.enabled' : 'plugins.store.status.disabled')}</span>
      {item.toggleSupported ? <button type="button" className="store-pill" onClick={() => void onToggle(item)} disabled={toggling} aria-pressed={item.enabled} aria-label={`${t(item.enabled ? 'plugins.marketplace.disable' : 'plugins.marketplace.enable')}: ${item.name}`}>{toggling ? <Loader2 size={14} className="animate-spin" /> : null}{t(item.enabled ? 'plugins.marketplace.disable' : 'plugins.marketplace.enable')}</button> : <span className="store-protected"><LockKeyhole size={13} />{t('plugins.marketplace.protected')}</span>}
    </div>
  </article>;
}

function MarketplaceCard({ item, t, onDownload, onOpen, installing, marketplaceReady }: { item: MarketplaceItem; t: Translate; onDownload: (item: MarketplaceItem) => void; onOpen: () => void; installing: boolean; marketplaceReady: boolean }) {
  useLocaleRefresh();
  return <article className="store-card"><button type="button" className="store-card-open" onClick={onOpen} aria-label={`${t('plugins.marketplace.viewDetails')}: ${item.name}`}><ExtensionIcon kind={item.type} iconUrl={item.icon_url} name={item.name} /><span className="store-card-copy"><strong>{item.name}{item.publisher.verified && <ShieldCheck size={14} />}</strong><span>{item.summary}</span><small>{item.publisher.name} · v{item.latest_version} · {t(`plugins.marketplace.kind.${item.type}`)}</small></span></button><div className="store-card-footer"><span>{item.review_count > 0 ? `★ ${item.rating.toFixed(1)} · ` : ''}{formatCount(item.downloads)} {t('plugins.marketplace.downloads')}</span><button type="button" className="store-pill" disabled={item.installed && !item.update_available || !marketplaceReady || !item.compatible || installing} onClick={() => void onDownload(item)}>{installing ? <Loader2 size={14} className="animate-spin" /> : null}{t(item.update_available ? 'plugins.marketplace.update' : item.installed ? 'plugins.store.nav.installed' : !item.compatible ? 'plugins.marketplace.incompatible' : installing ? 'plugins.marketplace.installing' : 'plugins.marketplace.install')}</button></div></article>;
}

function RatingStars({ rating, size = 'h-4 w-4' }: { rating: number; size?: string }) {
  useLocaleRefresh();
  return <span className="inline-flex items-center gap-0.5" aria-label={`${rating.toFixed(1)} / 5`} style={{ color: '#c27a13' }}>{[1, 2, 3, 4, 5].map((value) => <Star key={value} className={`${size} ${value <= Math.round(rating) ? 'fill-current' : ''}`} />)}</span>;
}

function ExtensionDetail({ selected, marketplaceDetail, versions, ratings, comments, onReviewsChanged, detailLoading, t, onToggle, onDownload, toggling, installing, marketplaceReady }: { selected: SelectedExtension; marketplaceDetail: MarketplaceDetail | null; versions: MarketplaceVersion[]; ratings: MarketplaceRating[]; comments: MarketplaceComment[]; onReviewsChanged: () => Promise<void>; detailLoading: boolean; t: Translate; onToggle: (item: InstalledExtension) => void; onDownload: DownloadVersion; toggling: boolean; installing: boolean; marketplaceReady: boolean }) {
  useLocaleRefresh();
  const marketplaceItem = selected.source === 'marketplace' ? selected.item : null;
  const name = marketplaceDetail?.name || marketplaceItem?.name || (selected.source === 'installed' ? selected.item.name : '');
  const description = marketplaceDetail?.description || marketplaceItem?.summary || (selected.source === 'installed' ? selected.item.description : '');
  const kind = marketplaceItem?.type || (selected.source === 'installed' ? selected.item.kind : 'plugin');
  const version = marketplaceDetail?.latest_version || marketplaceItem?.latest_version || (selected.source === 'installed' ? selected.item.version || '—' : '—');
  const publisher = marketplaceDetail?.publisher.name || marketplaceItem?.publisher.name || (selected.source === 'installed' ? t(`plugins.marketplace.origin.${selected.item.origin}`) : 'PoemAI');
  const rating = marketplaceDetail?.rating ?? marketplaceItem?.rating ?? 0;
  const reviewCount = marketplaceDetail?.review_count ?? marketplaceItem?.review_count ?? 0;
  const tags = marketplaceDetail?.tags || marketplaceItem?.tags || (selected.source === 'installed' ? selected.item.tags : []);
  const installedVersionForNotes = selected.source === 'marketplace' ? (selected.item.installed_version || '') : '';
  const installedVersionLabel = installedVersionForNotes || (selected.source === 'installed' ? selected.item.version || '' : '');
  const releases = visibleReleases(marketplaceDetail?.changelog || [], installedVersionForNotes);
  const reviews: MarketplaceReview[] = marketplaceDetail?.reviews?.length
    ? marketplaceDetail.reviews
    : [
      ...ratings.map((rating) => ({
        id: rating.id,
        author: { id: rating.user_id, name: rating.display_name || t('plugins.marketplace.anonymous'), avatar_url: rating.avatar_url },
        rating: rating.rating,
        content: rating.review_md,
        created_at: rating.created_at,
      })),
      ...comments.map((comment) => ({
        id: `comment-${comment.id}`,
        author: { id: comment.user_id || comment.author?.id, name: comment.display_name || comment.author?.display_name || comment.author?.name || t('plugins.marketplace.anonymous'), avatar_url: comment.avatar_url || comment.author?.avatar_url },
        rating: comment.rating || 0,
        content: comment.content || comment.review_md || '',
        created_at: comment.created_at,
      })),
    ];
  const distribution = marketplaceDetail?.rating_distribution || {};
  const distributionTotal = Object.values(distribution).reduce((sum, value) => sum + value, 0);
  return (
    <div className="mx-auto w-full max-w-5xl">
      <div className="flex flex-col gap-6 rounded-md border p-6 sm:flex-row sm:items-start" style={{ borderColor: `color-mix(in srgb, ${kindTone(kind)} 30%, var(--color-border))`, backgroundColor: `color-mix(in srgb, ${kindTone(kind)} 6%, var(--color-bg-canvas))`, boxShadow: `inset 4px 0 0 ${kindTone(kind)}` }}>
        <ExtensionIcon kind={kind} iconUrl={selected.source === 'installed' ? selected.item.iconUrl : marketplaceDetail?.icon_url || marketplaceItem?.icon_url} name={name} size="lg" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2"><h1 className="text-2xl font-semibold" style={{ color: 'var(--color-text-primary)' }}>{name}</h1>{(marketplaceDetail?.publisher.verified || marketplaceItem?.publisher.verified) && <span className="inline-flex" title={t('plugins.marketplace.verified')} aria-label={t('plugins.marketplace.verified')}><ShieldCheck className="h-5 w-5" style={{ color: 'var(--color-success)' }} /></span>}</div>
          <p className="mt-2 text-base leading-7" style={{ color: 'var(--color-text-secondary)' }}>{marketplaceDetail?.summary || marketplaceItem?.summary || description}</p>
          <div className="mt-4 flex flex-wrap items-center gap-x-3 gap-y-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}><span className="font-medium" style={{ color: kindTone(kind) }}>{publisher}</span><span className="opacity-40">·</span><span>v{version}</span><span className="opacity-40">·</span><span className="rounded px-2 py-1" style={{ backgroundColor: `color-mix(in srgb, ${kindTone(kind)} 14%, transparent)`, color: kindTone(kind) }}>{t(`plugins.marketplace.kind.${kind}`)}</span></div>
          {marketplaceItem && <div className="mt-4 flex flex-wrap items-center gap-3"><span className="flex items-center gap-2"><RatingStars rating={rating} size="h-5 w-5" /> <strong className="text-base" style={{ color: 'var(--color-text-primary)' }}>{rating ? rating.toFixed(1) : '—'}</strong> <span className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.reviewCount', { count: reviewCount })}</span></span></div>}
          {marketplaceDetail && <div className="mt-4 flex flex-wrap gap-3 text-sm">{marketplaceDetail.homepage_url && <a href={marketplaceDetail.homepage_url} target="_blank" rel="noreferrer" className="flex items-center gap-1" style={{ color: 'var(--color-accent)' }}><ExternalLink className="h-4 w-4" />{t('plugins.marketplace.homepage')}</a>}{marketplaceDetail.repository_url && <a href={marketplaceDetail.repository_url} target="_blank" rel="noreferrer" className="flex items-center gap-1" style={{ color: 'var(--color-accent)' }}><ExternalLink className="h-4 w-4" />{t('plugins.marketplace.repository')}</a>}</div>}
        </div>
        <div className="shrink-0">
          {selected.source === 'marketplace' ? <SettingsFieldHelp helpId="PluginMarketplaceModal:action12" choice><button type="button" onClick={() => void onDownload(selected.item)} disabled={selected.item.installed && !selected.item.update_available || !marketplaceReady || !selected.item.compatible || installing || detailLoading} className="flex items-center gap-2 rounded-md px-4 py-2.5 text-base font-medium disabled:cursor-not-allowed disabled:opacity-55" style={{ backgroundColor: marketplaceReady && selected.item.compatible ? kindTone(kind) : 'var(--color-bg-secondary)', color: marketplaceReady && selected.item.compatible ? 'white' : 'var(--color-text-secondary)', border: `1px solid color-mix(in srgb, ${kindTone(kind)} 32%, var(--color-border))` }}>{installing ? <Loader2 className="h-5 w-5 animate-spin" /> : selected.item.compatible ? <Download className="h-5 w-5" /> : <AlertTriangle className="h-5 w-5" />}{selected.item.update_available ? t('plugins.marketplace.update') : selected.item.installed ? t('plugins.store.nav.installed') : installing ? t('plugins.marketplace.installing') : selected.item.compatible ? t('plugins.marketplace.install') : t('plugins.marketplace.incompatible')}</button></SettingsFieldHelp> : !selected.item.toggleSupported ? <span className="flex items-center gap-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}><LockKeyhole className="h-5 w-5" />{t('plugins.marketplace.protected')}</span> : <SettingsFieldHelp helpId="PluginMarketplaceModal:action13" choice><button type="button" onClick={() => onToggle(selected.item)} disabled={!selected.item.toggleSupported || toggling} className="flex items-center gap-2 rounded-md px-4 py-2.5 text-base font-medium disabled:opacity-50" style={{ backgroundColor: selected.item.enabled ? 'color-mix(in srgb, var(--color-success) 16%, transparent)' : 'var(--hover-bg)', color: selected.item.enabled ? 'var(--color-success)' : 'var(--color-text-primary)', border: '1px solid color-mix(in srgb, currentColor 28%, transparent)' }}>{toggling ? <Loader2 className="h-5 w-5 animate-spin" /> : selected.item.enabled ? <ToggleRight className="h-5 w-5" /> : <ToggleLeft className="h-5 w-5" />}{selected.item.enabled ? t('plugins.marketplace.disable') : t('plugins.marketplace.enable')}</button></SettingsFieldHelp>}
        </div>
      </div>
      {detailLoading && <div className="flex items-center justify-center gap-2 py-8 text-sm" style={{ color: 'var(--color-text-secondary)' }}><Loader2 className="h-5 w-5 animate-spin" />{t('plugins.marketplace.loadingDetails')}</div>}
      <div className="grid gap-10 py-8 lg:grid-cols-[minmax(0,1fr)_270px]">
        <main className="min-w-0 space-y-10">
          {selected.source === 'installed' && selected.item.preflight && <section aria-label="Runtime preflight">
            <h2 className="text-lg font-semibold">{currentLocale().startsWith('zh') ? '运行环境检查' : 'Runtime preflight'}</h2>
            <p className="mt-2 text-sm" style={{ color: selected.item.preflight.ready ? 'var(--color-success)' : 'var(--color-danger)' }}>{selected.item.preflight.ready ? (currentLocale().startsWith('zh') ? '静态前置条件已满足；实际启动仍需权限、依赖和协议验证。' : 'Static prerequisites passed; startup still requires permission, dependency and protocol validation.') : (currentLocale().startsWith('zh') ? '存在需要修复的运行前置条件。' : 'Some runtime prerequisites require attention.')}</p>
            <div className="mt-3 space-y-3">{selected.item.preflight.checks.map((check, index) => <details key={`${check.code}:${index}`} open={check.status === 'error'} className="rounded-md border p-3 text-sm" style={{ borderColor: 'var(--color-border)' }}><summary className="cursor-pointer" style={{ color: check.status === 'error' ? 'var(--color-danger)' : check.status === 'pass' ? 'var(--color-success)' : 'var(--color-text-secondary)' }}>{check.status === 'pass' ? '✓' : check.status === 'error' ? '✕' : 'ⓘ'} {check.code}</summary><p className="mt-2 break-words">{check.message}</p>{check.remediation && <p className="mt-2 break-words" style={{ color: 'var(--color-text-secondary)' }}>{check.remediation}</p>}</details>)}</div>
          </section>}
          <section><h2 className="flex items-center gap-2 text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}><PackageCheck className="h-5 w-5" style={{ color: kindTone(kind) }} />{t('plugins.marketplace.overview')}</h2><div className="plugin-marketplace-markdown mt-4 text-[15px] leading-7" style={{ color: 'var(--color-text-secondary)' }}><ReactMarkdown remarkPlugins={[remarkGfm]}>{description}</ReactMarkdown></div><div className="mt-5 flex flex-wrap gap-2">{tags.map((tag) => <span key={tag} className="flex items-center gap-1.5 rounded px-2.5 py-1.5 text-sm" style={{ backgroundColor: `color-mix(in srgb, ${kindTone(kind)} 11%, transparent)`, color: kindTone(kind) }}><Tags className="h-4 w-4" />{tag}</span>)}</div></section>
          {selected.source === 'installed' && <section><h2 className="text-lg font-semibold">{t('plugins.marketplace.capabilities')}</h2><div className="store-detail-children">{selected.item.children.map((child) => <article key={`${child.kind}:${child.id}`}><strong>{child.name}</strong><span>{t(`plugins.marketplace.kind.${child.kind}`)}</span><p>{child.description}</p></article>)}</div><div className="mt-4 flex flex-wrap gap-2">{selected.item.capabilities.map((capability) => <span className="store-pill" key={capability}>{capability}</span>)}</div><details className="store-technical"><summary>{t('plugins.store.technical')}</summary><p>{selected.item.id}</p><p>{selected.item.source}</p><pre>{selected.item.detail}</pre></details></section>}
          {marketplaceDetail && <section><h2 className="flex items-center gap-2 text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}><ShieldCheck className="h-5 w-5" style={{ color: kindTone(kind) }} />{t('plugins.marketplace.permissions')}</h2>{marketplaceDetail.permissions.length ? <div className="mt-4 grid gap-3 sm:grid-cols-2">{marketplaceDetail.permissions.map((permission) => <div key={permission.name} className="rounded-md border p-3" style={{ borderColor: riskTone(permission.risk).border, backgroundColor: riskTone(permission.risk).background }}><div className="flex items-center justify-between gap-2"><strong className="text-sm" style={{ color: 'var(--color-text-primary)' }}>{permission.name}</strong><span className="rounded px-2 py-0.5 text-xs" style={{ color: riskTone(permission.risk).color, backgroundColor: riskTone(permission.risk).badge }}>{permission.risk}</span></div><p className="mt-2 text-sm leading-6" style={{ color: 'var(--color-text-secondary)' }}>{permission.description}</p></div>)}</div> : <p className="mt-4 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.noPermissions')}</p>}</section>}
          {marketplaceDetail && <section><h2 className="flex items-center gap-2 text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}><Boxes className="h-5 w-5" style={{ color: kindTone(kind) }} />{t('plugins.marketplace.capabilities')}</h2><div className="mt-4 grid gap-3 sm:grid-cols-2">{Object.entries(marketplaceDetail.capabilities).map(([capability, values]) => <div key={capability} className="rounded-md border p-3" style={{ borderColor: 'var(--color-border)' }}><strong className="text-sm" style={{ color: 'var(--color-text-primary)' }}>{t(`plugins.marketplace.capability.${capability}`)}</strong><p className="mt-2 break-words text-sm leading-6" style={{ color: 'var(--color-text-secondary)' }}>{values.length ? values.join(', ') : t('plugins.marketplace.none')}</p></div>)}</div></section>}
          {marketplaceItem && <section><h2 className="flex items-center gap-2 text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}><History className="h-5 w-5" style={{ color: kindTone(kind) }} />{t('plugins.marketplace.changelog')}</h2>{releases.length ? <div className="mt-4 space-y-5">{releases.map((release) => <div key={`${release.version}-${release.published_at}`} className="border-l-2 pl-5" style={{ borderColor: kindTone(kind) }}><div className="flex flex-wrap items-center gap-2 text-sm"><strong style={{ color: 'var(--color-text-primary)' }}>v{release.version}</strong>{release.breaking && <span className="rounded px-1.5 py-0.5 text-xs font-medium" style={{ color: 'var(--color-danger)', border: '1px solid var(--color-danger)' }}>{currentLocale().startsWith('zh') ? '重大更新' : 'Major'}</span>}{release.prerelease && <span className="rounded px-1.5 py-0.5 text-xs" style={{ color: 'var(--color-text-secondary)', border: '1px solid var(--color-border)' }}>{currentLocale().startsWith('zh') ? '预发布' : 'Pre-release'}</span>}<span style={{ color: 'var(--color-text-secondary)' }}>{formatDate(release.published_at)}</span></div><div className="plugin-marketplace-markdown mt-2 text-[15px] leading-7" style={{ color: 'var(--color-text-secondary)' }}>{release.content.trim() ? <ReactMarkdown remarkPlugins={[remarkGfm]}>{release.content}</ReactMarkdown> : <span>{currentLocale().startsWith('zh') ? '暂无更新说明。' : 'No release notes.'}</span>}</div></div>)}</div> : <p className="mt-4 text-[15px]" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.noChangelog')}</p>}</section>}
          {marketplaceItem && <section><h2 className="flex items-center gap-2 text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}><MessageSquareText className="h-5 w-5" style={{ color: kindTone(kind) }} />{t('plugins.marketplace.reviews')}</h2><ReviewComposer pluginId={marketplaceItem.id} onDone={onReviewsChanged} />{reviews.length ? <div className="mt-4 space-y-4">{reviews.map((review) => <div key={review.id} className="rounded-md border p-4" style={{ borderColor: `color-mix(in srgb, ${kindTone(kind)} 22%, var(--color-border))`, backgroundColor: `color-mix(in srgb, ${kindTone(kind)} 4%, transparent)` }}><div className="flex items-center justify-between gap-2"><span className="flex items-center gap-2 text-base font-medium" style={{ color: 'var(--color-text-primary)' }}><CircleUserIcon name={review.author.name} />{review.author.name}</span><span className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>{formatDate(review.created_at)}</span></div><div className="mt-2"><RatingStars rating={review.rating} /></div><div className="plugin-marketplace-markdown mt-3 text-[15px] leading-7" style={{ color: 'var(--color-text-secondary)' }}><ReactMarkdown remarkPlugins={[remarkGfm]}>{review.content}</ReactMarkdown></div>{String(review.id).startsWith('comment-') && <CommentActions commentId={String(review.id).slice(8)} onDone={onReviewsChanged} />}</div>)}</div> : <p className="mt-4 text-[15px]" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.noReviews')}</p>}</section>}
        </main>
        <aside className="space-y-7 border-t pt-6 lg:border-l lg:border-t-0 lg:pl-6 lg:pt-0" style={{ borderColor: 'var(--color-border)' }}>
          {marketplaceItem && versions.length > 0 && <MarketplaceVersionPicker key={`${marketplaceItem.id}:${marketplaceItem.installed_version || ''}`} item={marketplaceItem} versions={versions} onDownload={onDownload} disabled={installing || detailLoading || !marketplaceReady} />}
          <div><h3 className="text-sm font-semibold" style={{ color: kindTone(kind) }}>{t('plugins.marketplace.details')}</h3><dl className="mt-4 space-y-4 text-sm"><DetailRow icon={<Package className="h-4 w-4" />} label={t('plugins.marketplace.currentVersion')} value={`v${version}`} />{installedVersionLabel && <DetailRow icon={<PackageCheck className="h-4 w-4" />} label={t('plugins.store.nav.installed')} value={`v${installedVersionLabel}`} />}<DetailRow icon={<ShieldCheck className="h-4 w-4" />} label={t('plugins.marketplace.publisher')} value={publisher} /><DetailRow icon={<CalendarDays className="h-4 w-4" />} label={t('plugins.marketplace.created')} value={formatDate(marketplaceDetail?.created_at || marketplaceItem?.created_at)} /><DetailRow icon={<TrendingUp className="h-4 w-4" />} label={t('plugins.marketplace.updated')} value={formatDate(marketplaceDetail?.updated_at || marketplaceItem?.updated_at)} /><DetailRow icon={<Download className="h-4 w-4" />} label={t('plugins.marketplace.downloads')} value={marketplaceItem ? formatCount(marketplaceDetail?.downloads ?? marketplaceItem.downloads) : '—'} /><DetailRow icon={<ShieldCheck className="h-4 w-4" />} label={t('plugins.marketplace.source')} value={selected.source === 'installed' ? t(`plugins.marketplace.origin.${selected.item.origin}`) : t('plugins.marketplace.catalogSource')} />{marketplaceDetail?.repository_url && <div className="flex items-start gap-2"><span style={{ color: 'var(--color-text-secondary)' }}><ExternalLink className="h-4 w-4" /></span><dt className="min-w-0 flex-1" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.repository')}</dt><dd className="min-w-0 break-all text-right"><a href={marketplaceDetail.repository_url} target="_blank" rel="noreferrer" style={{ color: 'var(--color-accent)' }}>{marketplaceDetail.repository_url.replace(/^https?:\/\/(www\.)?/, '')}</a></dd></div>}{marketplaceDetail?.homepage_url && <div className="flex items-start gap-2"><span style={{ color: 'var(--color-text-secondary)' }}><ExternalLink className="h-4 w-4" /></span><dt className="min-w-0 flex-1" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.homepage')}</dt><dd className="min-w-0 break-all text-right"><a href={marketplaceDetail.homepage_url} target="_blank" rel="noreferrer" style={{ color: 'var(--color-accent)' }}>{marketplaceDetail.homepage_url.replace(/^https?:\/\/(www\.)?/, '')}</a></dd></div>}{marketplaceDetail?.license && <DetailRow icon={<PackageCheck className="h-4 w-4" />} label={t('plugins.marketplace.license')} value={marketplaceDetail.license} />}</dl></div>
          {marketplaceDetail && <div><h3 className="text-sm font-semibold" style={{ color: marketplaceDetail.compatibility.compatible ? 'var(--color-success)' : 'var(--color-danger)' }}>{t('plugins.marketplace.compatibility')}</h3><p className="mt-3 text-sm leading-6" style={{ color: 'var(--color-text-secondary)' }}>{marketplaceDetail.compatibility.compatible ? t('plugins.marketplace.compatible') : marketplaceDetail.compatibility.reason || t('plugins.marketplace.incompatible')}</p><div className="mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{marketplaceDetail.compatibility.platforms.join(', ')} · {marketplaceDetail.compatibility.architectures.join(', ')}</div></div>}
          {marketplaceItem && <div><h3 className="text-sm font-semibold" style={{ color: '#c27a13' }}>{t('plugins.marketplace.ratingBreakdown')}</h3><div className="mt-4 space-y-3">{[5, 4, 3, 2, 1].map((stars) => { const count = distribution[String(stars)] || 0; const percentage = distributionTotal ? count / distributionTotal : 0; return <div key={stars} className="flex items-center gap-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}><span className="w-3">{stars}</span><Star className="h-4 w-4" style={{ color: '#c27a13' }} /><span className="h-2 flex-1 overflow-hidden rounded-full" style={{ backgroundColor: 'var(--hover-bg)' }}><span className="block h-full rounded-full" style={{ width: `${percentage * 100}%`, backgroundColor: '#c27a13' }} /></span><span className="w-8 text-right text-xs">{count}</span></div>; })}</div></div>}
          {versions.length > 0 && <div><h3 className="text-sm font-semibold" style={{ color: kindTone(kind) }}>{t('plugins.marketplace.versions')}</h3><div className="mt-3 space-y-2">{versions.slice(0, 8).map((item) => <div key={item.id} className="flex items-center justify-between gap-2 rounded border px-2.5 py-2 text-sm" style={{ borderColor: 'var(--color-border)' }}><span style={{ color: 'var(--color-text-primary)' }}>v{item.version}</span><span className="text-xs" style={{ color: item.prerelease ? 'var(--color-warning)' : 'var(--color-text-secondary)' }}>{item.prerelease ? t('plugins.marketplace.prerelease') : formatDate(item.published_at)}</span></div>)}</div></div>}
        </aside>
      </div>
    </div>
  );
}

function ReviewComposer({ pluginId, onDone }: { pluginId: string; onDone: () => Promise<void> }) {
  const zh = currentLocale().startsWith('zh');
  const [rating, setRating] = useState(0);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const submit = async () => {
    if (rating < 1) { setMessage({ ok: false, text: zh ? '请先选择 1–5 星评分' : 'Pick a 1–5 star rating first' }); return; }
    setBusy(true); setMessage(null);
    try {
      await invoke('submit_marketplace_rating', { pluginId, request: { rating, review_md: text.trim() || null, version: null } });
      setText(''); setRating(0);
      setMessage({ ok: true, text: zh ? '已提交，感谢你的评价' : 'Submitted, thank you' });
      await onDone();
    } catch (error) { setMessage({ ok: false, text: formatInvokeError(error) }); }
    finally { setBusy(false); }
  };
  return <div className="mt-4 rounded-md border p-4" style={{ borderColor: 'var(--color-border)' }}>
    <div className="flex items-center gap-1" role="radiogroup" aria-label={zh ? '评分' : 'Rating'}>
      {[1, 2, 3, 4, 5].map((n) => <button key={n} type="button" role="radio" aria-checked={rating === n} aria-label={`${n}`} onClick={() => setRating(n)} className="text-2xl leading-none" style={{ color: n <= rating ? '#c27a13' : 'var(--color-text-secondary)', opacity: n <= rating ? 1 : 0.4 }}>★</button>)}
    </div>
    <textarea value={text} onChange={(e) => setText(e.target.value)} maxLength={2000} rows={3} placeholder={zh ? '写下你的使用体验（支持 Markdown，可选）' : 'Share your experience (Markdown, optional)'} className="mt-3 w-full rounded-md border bg-transparent p-2 text-sm" style={{ borderColor: 'var(--color-border)' }} />
    <div className="mt-2 flex items-center gap-3">
      <button type="button" disabled={busy} onClick={() => void submit()} className="rounded-md border px-3 py-1.5 text-sm" style={{ borderColor: 'var(--color-border)' }}>{busy ? (zh ? '提交中…' : 'Submitting…') : (zh ? '提交评价' : 'Submit review')}</button>
      {message && <span className="text-sm" role="status" style={{ color: message.ok ? 'var(--color-success)' : 'var(--color-danger)' }}>{message.text}</span>}
    </div>
  </div>;
}

function CommentActions({ commentId, onDone }: { commentId: string; onDone: () => Promise<void> }) {
  const zh = currentLocale().startsWith('zh');
  const [note, setNote] = useState<string | null>(null);
  const run = async (command: 'like_marketplace_comment' | 'report_marketplace_comment', args: Record<string, unknown>, ok: string) => {
    try { await invoke(command, args); setNote(ok); await onDone(); } catch (error) { setNote(formatInvokeError(error)); }
  };
  return <div className="mt-2 flex items-center gap-3 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
    <button type="button" onClick={() => void run('like_marketplace_comment', { commentId }, zh ? '已点赞' : 'Liked')}>{zh ? '点赞' : 'Like'}</button>
    <button type="button" onClick={() => void run('report_marketplace_comment', { commentId, reason: null }, zh ? '已举报' : 'Reported')}>{zh ? '举报' : 'Report'}</button>
    {note && <span role="status">{note}</span>}
  </div>;
}

/** 简易三段式版本比较：返回 a 相对 b 的大小（忽略预发布后缀；不合法的版本返回 NaN） */
function compareSemver(a: string, b: string): number {
  const parse = (v: string) => /^(\d+)\.(\d+)\.(\d+)/.exec(v.trim())?.slice(1, 4).map(Number);
  const x = parse(a); const y = parse(b);
  if (!x || !y) return Number.NaN;
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
  return 0;
}

/**
 * 详情页要显示的更新日志：已装旧版本时只显示比已装版本新的条目（升级前最关心“这次改了什么”，最多 10 条）；
 * 没装、已是最新或版本号不合法时显示最近 5 条，不会因为脏数据漏显示。
 */
export function visibleReleases(all: MarketplaceChangelog[], installedVersion: string): MarketplaceChangelog[] {
  if (installedVersion) {
    const newer = all.filter((entry) => compareSemver(entry.version, installedVersion) > 0);
    if (newer.length) return newer.slice(0, 10);
  }
  return all.slice(0, 5);
}

function riskTone(risk: string) {
  const normalized = risk.trim().toLowerCase();
  if (normalized === 'high' || normalized === 'critical') return { color: 'var(--color-danger)', border: 'color-mix(in srgb, var(--color-danger) 35%, var(--color-border))', background: 'color-mix(in srgb, var(--color-danger) 6%, transparent)', badge: 'color-mix(in srgb, var(--color-danger) 12%, transparent)' };
  if (normalized === 'medium') return { color: 'var(--color-warning)', border: 'color-mix(in srgb, var(--color-warning) 35%, var(--color-border))', background: 'color-mix(in srgb, var(--color-warning) 6%, transparent)', badge: 'color-mix(in srgb, var(--color-warning) 12%, transparent)' };
  return { color: 'var(--color-success)', border: 'color-mix(in srgb, var(--color-success) 35%, var(--color-border))', background: 'color-mix(in srgb, var(--color-success) 6%, transparent)', badge: 'color-mix(in srgb, var(--color-success) 12%, transparent)' };
}

function formatDate(value?: string) {
  if (!value) return '—';
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleDateString(currentLocale());
}

function formatCount(value: number) {
  return new Intl.NumberFormat(currentLocale(), { notation: value >= 10_000 ? 'compact' : 'standard', maximumFractionDigits: 1 }).format(value);
}

function Pagination({ page, totalPages, onChange, t }: { page: number; totalPages: number; onChange: (page: number) => void; t: Translate }) {
  useLocaleRefresh();
  if (totalPages <= 1) return null;
  return <div className="mt-5 flex items-center justify-center gap-3"><button type="button" className="interactive-icon flex h-9 w-9 items-center justify-center rounded-md disabled:opacity-40" disabled={page <= 1} onClick={() => onChange(page - 1)} title={t('plugins.marketplace.previousPage')}><ChevronLeft className="h-4 w-4" /></button><span className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>{t('plugins.marketplace.pageStatus', { page, total: totalPages })}</span><button type="button" className="interactive-icon flex h-9 w-9 items-center justify-center rounded-md disabled:opacity-40" disabled={page >= totalPages} onClick={() => onChange(page + 1)} title={t('plugins.marketplace.nextPage')}><ChevronRight className="h-4 w-4" /></button></div>;
}

function CircleUserIcon({ name }: { name: string }) {
  useLocaleRefresh();
  return <span className="flex h-7 w-7 items-center justify-center rounded-full text-sm font-semibold" style={{ backgroundColor: 'color-mix(in srgb, var(--color-accent) 14%, var(--hover-bg))', color: 'var(--color-accent)' }}>{name.slice(0, 1).toUpperCase()}</span>;
}

function DetailRow({ icon, label, value }: { icon: ReactNode; label: string; value: string }) {
  useLocaleRefresh();
  return <div className="flex items-start gap-2"><span style={{ color: 'var(--color-text-secondary)' }}>{icon}</span><dt className="min-w-0 flex-1" style={{ color: 'var(--color-text-secondary)' }}>{label}</dt><dd className="text-right" style={{ color: 'var(--color-text-primary)' }}>{value}</dd></div>;
}

function EmptyState({ text, onBrowse }: { text: string; onBrowse?: () => void }) {
  useLocaleRefresh();
  return (
    <div className="flex h-full min-h-48 flex-col items-center justify-center p-8">
      <div className="w-full max-w-md rounded-xl border-2 border-dashed p-8 text-center" style={{ borderColor: 'var(--color-border)' }}>
        <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-full" style={{ backgroundColor: 'var(--color-bg-secondary)' }}>
          <Package className="h-6 w-6" style={{ color: 'var(--color-text-secondary)' }} />
        </div>
        <p className="text-base font-medium" style={{ color: 'var(--color-text-primary)' }}>{text}</p>
        <p className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.2cee513cfe1b")}</p>
        {onBrowse && (
          <button type="button" onClick={onBrowse} className="mt-4 inline-flex items-center gap-2 rounded-lg px-4 py-2 text-sm font-medium" style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-primary)', border: '1px solid var(--color-border)' }}>
            <Plus className="h-4 w-4" />  {translateCurrent("ui.text.24597c11c3d4")} </button>
        )}
      </div>
    </div>
  );
}
