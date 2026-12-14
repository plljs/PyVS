import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { usePanelStore } from '../../stores/usePanelStore';
import { ApiModelPicker } from './ApiModelPicker';
import { PermissionPresetPicker } from './PermissionPresetPicker';
import { PluginSlot, runPluginCommand } from '../plugins/PluginSlot';
import { SlashCommandCatalog } from '../../commands/slashCommands';
import { useEffect, useMemo, useState, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Send, Square, Paperclip, AtSign, Command, X, ChevronDown, ChevronRight, Folder, Search } from 'lucide-react';
import { useMessageStore } from '../../stores/useMessageStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { useSessionStore } from '../../stores/useSessionStore';
import {
  executeLocalSlashCommand,
  matchSlashCommands,
  resolveSlashCommand,
  type SlashCommand,
} from '../../commands/slashCommands';
import { useUIStore } from '../../stores/useUIStore';
import { useI18n, translate } from '../../i18n';
import { formatInvokeError, mcpConsentServerFromError } from '../../utils/errors';
import { buildAgentCatalog } from '../../utils/agentCatalog';

interface InputComposerProps {
  className?: string;
}

interface AttachedFile {
  name: string;
  size: number;
  content: string;
  path?: string;
  kind?: 'text' | 'image' | 'audio' | 'url' | 'file';
}

interface PromptTemplate {
  id: string;
  name: string;
  category: string;
  content: string;
  description: string;
}

interface GuiSlashCommandResponse {
  sessionId?: string;
  output: string;
  refreshMessages: boolean;
  sessionTitle?: string;
  followUpPrompt?: string;
}

interface ApiProfileOption {
  id: string;
  name: string;
  provider: string;
  base_url: string;
  api_key: string;
  model: string;
  models: string[];
  kind: string;
  enabled: boolean;
}

export function InputComposer({ className = '' }: InputComposerProps) {
  useLocaleRefresh();
  const [content, setContent] = useState('');
  const [attachments, setAttachments] = useState<AttachedFile[]>([]);
  const [templates, setTemplates] = useState<PromptTemplate[]>([]);
  const [showAgentMenu, setShowAgentMenu] = useState(false);
  const [agentSearch, setAgentSearch] = useState('');
  const [expandedAgentFolders, setExpandedAgentFolders] = useState<Set<string>>(new Set());
  const [showCommandMenu, setShowCommandMenu] = useState(false);
  const [selectedCommandIndex, setSelectedCommandIndex] = useState(0);
  const [attachmentError, setAttachmentError] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<ApiProfileOption[]>([]);
  const [activatingProfile, setActivatingProfile] = useState(false);
  const profileSwitchInFlight = useRef(false);
  const [profileBySession, setProfileBySession] = useState<Record<string, { profileId: string; model: string }>>({});
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const commandInFlight = useRef(false);
  const sendMessage = useMessageStore((state) => state.sendMessage);
  const cancelQuery = useMessageStore((state) => state.cancelQuery);
  const isQuerying = useMessageStore((state) => state.isQuerying);
  const currentSession = useSessionStore((state) => state.currentSession);
  const config = useConfigStore((state) => state.config);
  const [commandCatalog] = useState(() => new SlashCommandCatalog());
  useEffect(() => commandCatalog.mount(), [commandCatalog]);
  const addToast = useUIStore((state) => state.addToast);
  const { t } = useI18n();
  const sessionKey = currentSession?.id || '__current__';
  useEffect(() => {
    const restore = (event: Event) => {
      const detail = (event as CustomEvent<{ sessionId: string; text: string }>).detail;
      if (detail?.sessionId !== currentSession?.id) return;
      setContent(detail.text); setAttachments([]); inputRef.current?.focus();
    };
    window.addEventListener('poemai:restore-draft', restore);
    return () => window.removeEventListener('poemai:restore-draft', restore);
  }, [currentSession?.id]);

  const selectedProfile = profileBySession[sessionKey];
  const selectedProfileData = profiles.find((profile) => profile.id === selectedProfile?.profileId);
  const availableModels = useMemo(() => {
    if (!selectedProfileData) return [];
    return Array.from(new Set(
      (selectedProfileData.models?.length ? selectedProfileData.models : [selectedProfileData.model])
        .map((model) => model.trim())
        .filter(Boolean),
    ));
  }, [selectedProfileData]);
  const agentCatalog = useMemo(
    () => buildAgentCatalog(config?.agents || [], agentSearch, t),
    [config?.agents, agentSearch, t],
  );
  const showingAgentSearchResults = agentSearch.trim().length > 0;

  const toggleAgentFolder = (folderId: string) => {
    setExpandedAgentFolders((current) => {
      const next = new Set(current);
      if (next.has(folderId)) next.delete(folderId);
      else next.add(folderId);
      return next;
    });
  };

  // Reload when the saved configuration changes so a profile created in
  // settings shows up without restarting the app.
  useEffect(() => {
    let cancelled = false;
    const refreshProfiles = () => {
      void invoke<ApiProfileOption[]>('list_api_profiles')
        .then((items) => { if (!cancelled) setProfiles(items.filter((item) => item.enabled && (item.kind === 'text' || item.kind === 'both'))); })
        .catch((error) => console.error('Failed to load API profiles:', error));
    };
    refreshProfiles();
    window.addEventListener('poem:api-profiles-updated', refreshProfiles);
    return () => { cancelled = true; window.removeEventListener('poem:api-profiles-updated', refreshProfiles); };
  }, [config?.provider, config?.model, config?.base_url, config?.api_key]);

  // First-time setup: with exactly one text profile and no usable runtime
  // configuration, activate it so chat works without a manual selection.
  const autoActivated = useRef<string | null>(null);
  useEffect(() => {
    if (!config || profiles.length !== 1) return;
    const only = profiles[0];
    if (config.api_key?.trim() && config.model?.trim()) return;
    if (autoActivated.current === only.id) return;
    autoActivated.current = only.id;
    void selectProfile(only.id);
  }, [config, profiles]);

  useEffect(() => {
    if (!config || profiles.length === 0 || activatingProfile) return;
    const existing = profileBySession[sessionKey];
    const matchesConfig = (profile: ApiProfileOption) => profile.provider === config.provider
      && profile.base_url.replace(/\/+$/, '') === config.base_url.replace(/\/+$/, '')
      && profile.api_key === config.api_key
      && (profile.models?.length ? profile.models : [profile.model]).includes(config.model);
    const match = profiles.find(profile => profile.id === existing?.profileId && matchesConfig(profile))
      || profiles.find(matchesConfig) || profiles.find(profile => profile.provider === config.provider)
      || (profiles.length === 1 ? profiles[0] : undefined);
    const configuredModel = config.model?.trim();
    const models = match
      ? Array.from(new Set(
        (match.models?.length ? match.models : [match.model])
          .map((model) => model.trim())
          .filter(Boolean),
      ))
      : [];
    const model = configuredModel && models.includes(configuredModel)
      ? configuredModel
      : models[0] || match?.model || configuredModel || '';
    if (match && (!existing || existing.profileId !== match.id || existing.model !== model)) {
      setProfileBySession((current) => ({
        ...current,
        [sessionKey]: { profileId: match.id, model },
      }));
    }
  }, [config, profiles, profileBySession, sessionKey, activatingProfile]);

  const selectProfile = async (profileId: string) => {
    if (profileSwitchInFlight.current) return;
    const profile = profiles.find((item) => item.id === profileId);
    if (!profile) return;
    const configStore = useConfigStore.getState();
    const workspace = configStore.settingsWorkspace || configStore.config?.working_directory || '';
    profileSwitchInFlight.current = true;
    setActivatingProfile(true);
    try {
      await configStore.activateApiProfile(profileId, workspace);
      if (useConfigStore.getState().settingsWorkspace !== workspace
        || (useSessionStore.getState().currentSession?.id || '__current__') !== sessionKey) return;
      const model = useConfigStore.getState().config?.model || profile.model;
      setProfileBySession((current) => ({ ...current, [sessionKey]: { profileId, model } }));
    } catch (error) {
      // The store reports the failure in the GUI. Retain the previous selection
      // and draft so the user can retry without sending through stale credentials.
      console.warn('[input-composer] failed to activate selected profile', formatInvokeError(error));
    } finally {
      profileSwitchInFlight.current = false;
      setActivatingProfile(false);
    }
  };

  const selectModel = (model: string) => {
    if (!selectedProfile || profileSwitchInFlight.current) return;
    const normalized = model.trim();
    if (!normalized || (availableModels.length > 0 && !availableModels.includes(normalized))) return;
    const nextSelection = { ...selectedProfile, model: normalized };
    setProfileBySession((current) => ({
      ...current,
      [sessionKey]: nextSelection,
    }));
    // Keep the shared runtime configuration in sync immediately. The request path
    // still sends an explicit apiModel, but other UI surfaces and later sessions
    // must not revert to the stale configured model.
    const configStore = useConfigStore.getState();
    configStore.updateConfig({ model: normalized });
    const currentConfig = useConfigStore.getState().config;
    if (currentConfig) {
      void configStore.saveConfigPatch({ model: normalized }).catch((error) => {
        console.warn('[input-composer] failed to persist selected model', error);
      });
    }
  };
  const [catalogRevision, setCatalogRevision] = useState(0);
  const controlCommand = /^\/(goal|compose)(?:\s+(status|pause|cancel))?\s*$/i.test(content.trim());
  const commandMatches = useMemo(
    () => matchSlashCommands(content, commandCatalog.commands(currentSession?.id)).slice(0, 18),
    [content, catalogRevision, commandCatalog, currentSession?.id, config],
  );

  const slashTypedRef = useRef(false);
  useEffect(() => {
    if (content.trimStart().startsWith('/')) {
      slashTypedRef.current = true;
      setShowCommandMenu(true);
      setShowAgentMenu(false);
      setSelectedCommandIndex(0);
    } else if (slashTypedRef.current) {
      // 删除 "/" 后自动关闭由输入触发的命令弹窗
      slashTypedRef.current = false;
      setShowCommandMenu(false);
    }
  }, [content]);

  // 只在影响命令目录的内容变化时刷新；保存无关设置（如思考强度）不应触发重新加载
  const commandSourceKey = useMemo(() => JSON.stringify([config?.skills ?? [], config?.agents ?? [], config?.working_directory ?? '']), [config?.skills, config?.agents, config?.working_directory]);
  useEffect(() => {
    let disposed = false;
    const refresh = () => {
      setCatalogRevision(value => value + 1);
      void commandCatalog.refresh(currentSession?.id, () => !disposed).then(updated => {
        if (updated && !disposed) setCatalogRevision(value => value + 1);
      }).catch(error => console.warn('Shared command catalog unavailable:', error));
    };
    refresh();
    window.addEventListener('poem-plugin-catalog-changed', refresh);
    return () => { disposed = true; window.removeEventListener('poem-plugin-catalog-changed', refresh); };
  }, [currentSession?.id, commandSourceKey, commandCatalog]);

  const handleSubmit = async () => {
    if (commandInFlight.current || profileSwitchInFlight.current) return;
    if ((!content.trim() && attachments.length === 0) || (isQuerying && !controlCommand)) return;

    const normalizedContent = content.trim();
    const resolvedCommand = attachments.length === 0 ? resolveSlashCommand(normalizedContent, commandCatalog.commands(currentSession?.id)) : null;
    if (resolvedCommand) {
      commandInFlight.current = true;
      try {
        if (resolvedCommand.command.process) {
          // Plugin-process command: wake the plugin with the session and typed arguments.
          const { pluginId, name } = resolvedCommand.command.process;
          const sessionId = currentSession?.id || await usePanelStore.getState().createSessionAndBindPanel();
          setContent(current => current === content ? '' : current);
          setShowCommandMenu(false);
          // Do not hold the submit lock while the plugin works: normal messages must stay sendable.
          commandInFlight.current = false;
          void runPluginCommand(pluginId, name, sessionId, resolvedCommand.args);
          return;
        }
        if (resolvedCommand.command.plugin) {
          const binding = resolvedCommand.command.binding;
          if (!binding) throw new Error('Plugin command catalog is stale; refresh the menu');
          await sendMessage(`/${binding.name} ${resolvedCommand.args}`.trim(), selectedProfile?.profileId, selectedProfile?.model, undefined, binding);
          setContent(current => current === content ? '' : current);
          setShowCommandMenu(false);
          return;
        }
        const handled = await executeLocalSlashCommand(resolvedCommand.command, resolvedCommand.args);
        if (handled) {
          setContent(current => current === content ? '' : current);
          setShowCommandMenu(false);
          return;
        }
        const sessionId = currentSession?.id || await usePanelStore.getState().createSessionAndBindPanel();
        const response = await invoke<GuiSlashCommandResponse>('execute_gui_slash_command', {
          command: resolvedCommand.command.id,
          args: resolvedCommand.args,
          sessionId,
        });
        setContent(current => current === content ? '' : current);
        setShowCommandMenu(false);
        if (response.sessionId) {
          await useSessionStore.getState().refreshSessions();
          await usePanelStore.getState().openSession(response.sessionId);
        }
        if (response.output && !response.refreshMessages) addToast({ type: 'info', message: response.output, duration: 10000 });
        await useConfigStore.getState().loadConfig();
        if (response.refreshMessages) {
          await useMessageStore.getState().loadMessages();
        }
        if (response.sessionTitle) {
          await useSessionStore.getState().updateTitle(sessionId, response.sessionTitle);
        }
        if (response.followUpPrompt?.trim()) {
          if (useSessionStore.getState().currentSession?.id !== sessionId) {
            addToast({ type: 'warning', message: 'Command completed in its original session. Return to that session to continue the task.' });
          } else {
            await sendMessage(response.followUpPrompt.trim(), selectedProfile?.profileId, selectedProfile?.model);
          }
        }
        return;
      } catch (error) {
        const failure = formatInvokeError(error);
        const consentServer = mcpConsentServerFromError(failure);
        addToast({ type: 'error', message: t('gui.commandFailed', { error: failure }), duration: consentServer ? 12000 : undefined,
          action: consentServer ? { label: t('mcp.consent.toastAction'), onClick: () => useUIStore.getState().requestMcpConsent(consentServer) } : undefined });
        return;
      } finally {
        commandInFlight.current = false;
      }
    }

    if (normalizedContent.startsWith('/') && attachments.length === 0) {
      const name = normalizedContent.slice(1).split(/\s/)[0];
      const knownSkill = config?.skills?.some(skill => skill.name === name && skill.enabled);
      const template = templates.find(item => item.id === name);
      if (template) {
        const args = normalizedContent.slice(name.length + 1).trim();
        await sendMessage(`${template.content}\n${args}`.trim(), selectedProfile?.profileId, selectedProfile?.model);
        setContent(''); return;
      }
      if (!knownSkill) { addToast({ type: 'error', message: `Unknown or disabled command: /${name}` }); return; }
    }

    const messageContent = buildMessageContent(normalizedContent, attachments);
    setContent('');
    setAttachments([]);
    setShowAgentMenu(false);
    setShowCommandMenu(false);

    try {
      await sendMessage(messageContent, selectedProfile?.profileId, selectedProfile?.model);

    } catch (error) {
      setContent(current => current || content);
      setAttachments(current => current.length ? current : attachments);
      addToast({ type: 'error', message: formatInvokeError(error) });
      console.error('Failed to send message:', error);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (showCommandMenu && commandMatches.length > 0) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setSelectedCommandIndex((index) => (index + 1) % commandMatches.length);
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setSelectedCommandIndex((index) => (index + commandMatches.length - 1) % commandMatches.length);
        return;
      }
      if (e.key === 'Tab') {
        e.preventDefault();
        selectBuiltinCommand(commandMatches[selectedCommandIndex]);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        setShowCommandMenu(false);
        return;
      }
    }
    // Enter that confirms an IME composition must not send the message.
    if (e.nativeEvent.isComposing || e.keyCode === 229) {
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      if (showCommandMenu && commandMatches.length > 0 && content.trim().startsWith('/')) {
        const exact = resolveSlashCommand(content, commandCatalog.commands(currentSession?.id));
        if (!exact) {
          selectBuiltinCommand(commandMatches[selectedCommandIndex]);
          return;
        }
      }
      handleSubmit();
    }
  };

  const handleCancel = async () => {
    await cancelQuery();
  };

  const handleAttachClick = () => {
    fileInputRef.current?.click();
  };

  const addFiles = async (files: File[]) => {
    setAttachmentError(null);
    const next: AttachedFile[] = [];
    for (const file of files) {
      try {
        const image = /image\/(png|jpeg|gif|webp)/.test(file.type);
        const audioMime: Record<string,string> = {wav:'audio/wav',mp3:'audio/mpeg',m4a:'audio/mp4',ogg:'audio/ogg',webm:'audio/webm',flac:'audio/flac'};
        const audio = audioMime[file.name.split('.').pop()?.toLowerCase() || ''] || (/^audio\/(wav|mpeg|mp3|mp4|ogg|webm|flac)$/.test(file.type) ? file.type : undefined);
        if (file.size > (image ? 8 * 1024 * 1024 : isLikelyTextFile(file) ? 512 * 1024 : 20 * 1024 * 1024)) throw new Error(translateCurrent("ui.text.4b5549d22c61"));
        if (image || audio) {
          const data = await new Promise<string>((resolve, reject) => { const reader = new FileReader(); reader.onload = () => resolve(String(reader.result)); reader.onerror = () => reject(new Error(translateCurrent("ui.text.ddc0de2f423d"))); reader.readAsDataURL(file); });
          next.push({name:file.name || 'clipboard.png',size:file.size,content:audio ? data.replace(/^data:[^;]*;/, `data:${audio};`) : data,kind:audio ? 'audio' : 'image'});
        } else {
          if (!isLikelyTextFile(file) && !getNativeFilePath(file)) {
            if(!currentSession?.id) throw new Error(translateCurrent("ui.text.56839d49ffca"));
            const data=await new Promise<string>((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>resolve(String(reader.result).split(',')[1]);reader.onerror=()=>reject(new Error(translateCurrent("ui.text.2c87b282d9f2")));reader.readAsDataURL(file);});
            next.push(await invoke<AttachedFile>('store_binary_attachment',{name:file.name,data,sessionId:currentSession.id}));
          } else next.push(await readAttachmentViaBackend(file, currentSession?.id));
        }
      } catch (error) { setAttachmentError(`${file.name}: ${formatInvokeError(error)}`); }
    }
    setAttachments(current => {
      if (current.length + next.length > 8) setAttachmentError(translateCurrent("ui.text.d5cba15754ae"));
      return [...current,...next].slice(0,8);
    });
  };
  const handleFilesSelected = async (event: React.ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(event.target.files || []); event.target.value = '';
    await addFiles(files);
  };
  const handlePaste = (event: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const files = Array.from(event.clipboardData.files);
    if (files.length) { event.preventDefault(); void addFiles(files); return; }
    const text = event.clipboardData.getData('text/plain');
    if (!text) {
      void invoke<string[]>('clipboard_file_paths').then(async paths=> {
        for(const path of paths) {
          try { const file=await invoke<AttachedFile>('read_text_attachment',{path,sessionId:currentSession?.id}); setAttachments(current=>[...current,file].slice(0,8)); }
          catch(error) {setAttachmentError(formatInvokeError(error));}
        }
      }).catch(error=>setAttachmentError(formatInvokeError(error)));
      return;
    }
    const uri = event.clipboardData.getData('text/uri-list').split(/\r?\n/).find(line => line && !line.startsWith('#')) || text.trim();
    const url = /^https?:\/\/[^\s]+$/i.test(uri);
    if (/^(?:[A-Za-z]:[\\/]|file:\/\/)/.test(uri)) {
      event.preventDefault();
      let path=uri;
      try { if (uri.startsWith('file:')) path=decodeURIComponent(new URL(uri).pathname).replace(/^\/([A-Za-z]:)/,'$1'); } catch { /* backend reports invalid path */ }
      void invoke<AttachedFile>('read_text_attachment',{path,sessionId:currentSession?.id}).then(file=>setAttachments(current=>[...current,file].slice(0,8))).catch(error=>setAttachmentError(formatInvokeError(error)));
      return;
    }
    if (text.length >= 2000 || text.split('\n').length >= 40 || url) {
      event.preventDefault();
      if (attachments.length >= 8) { setAttachmentError(translateCurrent("ui.text.e84817040887")); return; }
      setAttachments(current => [...current,{name:url ? uri : translateCurrent("ui.text.2a2169837032"),size:new Blob([text]).size,content:url ? uri : text,kind:url ? 'url' : 'text'}]);
    }
  };

  const loadTemplates = async () => {
    if (templates.length > 0) return;
    try {
      setTemplates(await invoke<PromptTemplate[]>('list_prompt_templates'));
    } catch (error) {
      console.error('Failed to load prompt templates:', error);
    }
  };

  const insertText = (text: string) => {
    const textarea = inputRef.current;
    if (!textarea) {
      setContent((value) => `${value}${text}`);
      return;
    }

    const start = textarea.selectionStart;
    const end = textarea.selectionEnd;
    const next = `${content.slice(0, start)}${text}${content.slice(end)}`;
    setContent(next);
    requestAnimationFrame(() => {
      textarea.focus();
      const cursor = start + text.length;
      textarea.setSelectionRange(cursor, cursor);
    });
  };

  const insertAgentMention = (agentName: string) => {
    insertText(`@${agentName} `);
    setShowAgentMenu(false);
  };

  const insertCommand = (template: PromptTemplate) => {
    const command = `/${template.id} `;
    if (content.trim().length === 0) {
      setContent(command);
      requestAnimationFrame(() => inputRef.current?.focus());
    } else {
      insertText(command);
    }
    setShowCommandMenu(false);
  };

  const selectBuiltinCommand = (command: SlashCommand | undefined) => {
    if (!command) return;
    setContent(`/${command.id}${command.local ? '' : ' '}`);
    setSelectedCommandIndex(0);
    setShowCommandMenu(Boolean(command.local));
    requestAnimationFrame(() => inputRef.current?.focus());
  };

  const placeholderText = activatingProfile ? t('common.loading') : config?.api_key?.trim()
    ? t('conversation.inputPlaceholder')
    : t('conversation.apiKeyPlaceholder');
  const hasResolvedSlashCommand = attachments.length === 0 && resolveSlashCommand(content.trim(), commandCatalog.commands(currentSession?.id)) !== null;
  const canSend = !activatingProfile && (content.trim().length > 0 || attachments.length > 0)
    && (!!config?.api_key?.trim() || hasResolvedSlashCommand);

  return (
    <div className={className}>
      <div
        onDragOver={e=>{if(e.dataTransfer.types.includes('Files'))e.preventDefault();}}
        onDrop={e=>{if(e.dataTransfer.files.length){e.preventDefault();void addFiles(Array.from(e.dataTransfer.files));}}}
        className="composer-card glass-surface relative flex min-h-[112px] flex-col gap-2 rounded-2xl px-4 py-3.5 transition-smooth"
        style={{
          borderColor: 'transparent',
          boxShadow: 'var(--composer-shadow), inset 0 1px 3px rgba(0,0,0,0.25)',
        }}
      >
      {attachments.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {attachments.map((file, index) => (
            <div
              key={`${file.name}-${index}`}
              className="flex min-w-0 items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs transition-fast"
              style={{
                backgroundColor: 'color-mix(in srgb, var(--glass-bg-strong) 72%, transparent)',
                color: 'var(--color-text-secondary)',
              }}
            >
              <>{file.kind === 'image' ? <img src={file.content} alt={file.name} className="h-10 w-10 rounded object-cover" /> : <Paperclip className="w-4 h-4" />}</>
              <div className="min-w-0"><span className="block max-w-48 truncate" title={file.name}>{file.name}</span>
              {file.kind === 'audio' && <audio controls preload="metadata" src={file.content} className="h-8 max-w-[240px]" />}
              {(file.kind === 'text' || !file.kind) && <button type="button" className="underline" onClick={() => {
                const area=inputRef.current; const start=area?.selectionStart ?? content.length; const end=area?.selectionEnd ?? start;
                setContent(content.slice(0,start)+file.content+content.slice(end));
                setAttachments(current=>current.filter((_,i)=>i!==index)); area?.focus();
              }}>{translateCurrent("ui.text.5a5dcb28e337")}</button>}</div>
              <span className="shrink-0">{formatBytes(file.size)}</span>
              <button
                onClick={() => setAttachments((current) => current.filter((_, i) => i !== index))}
                className="rounded p-0.5 transition-fast hover:bg-black/5 dark:hover:bg-white/5"
                title={t('input.removeAttachment')}
                type="button"
              >
                <X className="w-3 h-3" />
              </button>
            </div>
          ))}
        </div>
      )}

      {attachmentError && (
        <div className="text-xs" style={{ color: 'var(--color-warning)' }}>
          {attachmentError}
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col gap-2">
        <textarea
          ref={inputRef}
          value={content}
          onChange={(e) => setContent(e.target.value)}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
          placeholder={placeholderText}
          className="composer-textarea min-h-0 flex-1 resize-none overflow-y-auto px-1 py-0.5 text-[14px] leading-6 outline-none"
          rows={2}
          style={{
            backgroundColor: 'transparent',
            color: 'var(--color-text-primary)',
            maxHeight: '168px',
          }}
        />

        <div className="composer-toolbar flex flex-wrap items-center gap-2">
          <PermissionPresetPicker />
          {profiles.length > 0 && <ApiModelPicker profiles={profiles} profileId={selectedProfile?.profileId} model={availableModels.includes(selectedProfile?.model || '') ? selectedProfile?.model : availableModels[0] || ''} models={availableModels} onProfile={selectProfile} onModel={selectModel} disabled={activatingProfile} />}
          <div className="composer-tools flex items-center gap-0.5">
          <input
            ref={fileInputRef}
            type="file"
            multiple
            className="hidden"
            onChange={handleFilesSelected}
          />
          <button
            onClick={handleAttachClick}
            className="interactive-icon flex h-8 w-8 items-center justify-center rounded-md transition-fast"
            style={{ color: 'var(--color-text-secondary)' }}
            title={t('input.attachTextFile')}
            type="button"
          >
            <Paperclip className="w-4 h-4" />
          </button>
          <PluginSlot name="input.toolbar" className="contents" context={{ sessionId: currentSession?.id }} />
          <button
            onClick={() => {
              setShowAgentMenu((value) => !value);
              setShowCommandMenu(false);
              setAgentSearch('');
            }}
            className="interactive-icon flex h-8 w-8 items-center justify-center rounded-md transition-fast"
            style={{ color: showAgentMenu ? 'var(--color-accent)' : 'var(--color-text-secondary)' }}
            title={t('input.mentionAgent')}
            type="button"
          >
            <AtSign className="w-4 h-4" />
          </button>
          <button
            onClick={() => {
              loadTemplates();
              setShowCommandMenu((value) => !value);
              setShowAgentMenu(false);
              setSelectedCommandIndex(0);
            }}
            className="interactive-icon flex h-8 w-8 items-center justify-center rounded-md transition-fast"
            style={{ color: showCommandMenu ? 'var(--color-accent)' : 'var(--color-text-secondary)' }}
            title={t('input.slashCommand')}
            type="button"
          >
            <Command className="w-4 h-4" />
          </button>
          </div>

        {isQuerying && !controlCommand ? (
          <button
            onClick={handleCancel}
            className="ml-auto flex h-8 items-center gap-1 rounded-md px-2.5 text-[13px] font-medium transition-fast active:scale-[0.98]"
            style={{
              backgroundColor: 'var(--color-danger)',
              color: 'white',
            }}
            title={t('input.stopQuery')}
            type="button"
          >
            <Square className="w-4 h-4" />
            <span className="composer-submit-label text-sm">{t('common.stop')}</span>
          </button>
        ) : (
          <button
            onClick={handleSubmit}
            disabled={!canSend}
            className="ml-auto flex h-9 items-center gap-1.5 rounded-lg px-3.5 text-[13px] font-semibold transition-fast active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-50"
            style={{
              backgroundColor: canSend ? 'var(--color-text-primary)' : 'var(--color-bg-secondary)',
              color: canSend ? 'var(--color-bg-canvas)' : 'var(--color-text-secondary)',
              boxShadow: canSend ? '0 4px 12px color-mix(in srgb, var(--color-text-primary) 24%, transparent)' : 'none',
            }}
            title={t('input.sendMessage')}
            type="button"
          >
            <Send className="w-4 h-4" />
            <span className="composer-submit-label text-sm">{t('common.submit')}</span>
          </button>
        )}

        </div>
      </div>

      {showAgentMenu && (
        <div
          className="composer-popover glass-surface absolute left-2 bottom-full mb-2 w-[min(24rem,calc(100vw-1rem))] max-h-[28rem] overflow-auto rounded-md p-1 shadow-dropdown"
          style={{
            borderColor: 'var(--color-border)',
            zIndex: 30,
          }}
        >
          {(config?.agents || []).length === 0 ? (
            <div className="px-2 py-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('input.noAgents')}
            </div>
          ) : (
            <>
              <div className="sticky top-0 z-10 p-1" style={{ backgroundColor: 'var(--color-bg-secondary)' }}>
                <label className="flex h-8 items-center gap-2 rounded-md px-2" style={{ backgroundColor: 'var(--color-bg-main)', color: 'var(--color-text-secondary)' }}>
                  <Search className="h-3.5 w-3.5 shrink-0" />
                  <input
                    autoFocus
                    aria-label={t('agentCatalog.searchLabel')}
                    className="min-w-0 flex-1 bg-transparent text-sm outline-none"
                    value={agentSearch}
                    onChange={(event) => setAgentSearch(event.target.value)}
                    placeholder={t('agentCatalog.searchPlaceholder')}
                    style={{ color: 'var(--color-text-primary)' }}
                  />
                  {agentSearch && (
                    <button type="button" onClick={() => setAgentSearch('')} title={t('agentCatalog.clearSearch')} className="p-0.5">
                      <X className="h-3.5 w-3.5" />
                    </button>
                  )}
                </label>
              </div>
              {agentCatalog.length === 0 ? (
                <div className="px-2 py-3 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('agentCatalog.noMatches')}</div>
              ) : agentCatalog.map((category) => {
                const categoryOpen = showingAgentSearchResults || expandedAgentFolders.has(category.id);
                return (
                  <div key={category.id} className="py-0.5">
                    <button
                      type="button"
                      onClick={() => toggleAgentFolder(category.id)}
                      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm font-medium hover:bg-black/5 dark:hover:bg-white/5"
                      style={{ color: 'var(--color-text-primary)' }}
                    >
                      {categoryOpen ? <ChevronDown className="h-3.5 w-3.5 shrink-0" /> : <ChevronRight className="h-3.5 w-3.5 shrink-0" />}
                      <Folder className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--color-accent)' }} />
                      <span className="truncate">{category.name}</span>
                    </button>
                    {categoryOpen && category.families.map((family) => {
                      const familyOpen = showingAgentSearchResults || expandedAgentFolders.has(family.id);
                      return (
                        <div key={family.id} className="ml-3">
                          <button
                            type="button"
                            onClick={() => toggleAgentFolder(family.id)}
                            className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs font-medium hover:bg-black/5 dark:hover:bg-white/5"
                            style={{ color: 'var(--color-text-secondary)' }}
                          >
                            {familyOpen ? <ChevronDown className="h-3.5 w-3.5 shrink-0" /> : <ChevronRight className="h-3.5 w-3.5 shrink-0" />}
                            <span className="truncate">{family.name}</span>
                            <span className="ml-auto shrink-0">{family.agents.length}</span>
                          </button>
                          {familyOpen && family.agents.map((agent) => (
                            <button
                              key={agent.id}
                              // 发送稳定的运行时 ID。显示名称可能被本地化，不能作为
                              // launch_agent_worker 的 role，否则内置 MCP/Skill 无法命中。
                              onClick={() => agent.enabled && insertAgentMention(agent.id)}
                              disabled={!agent.enabled}
                              className="ml-5 w-[calc(100%-1.25rem)] rounded-md px-2 py-1.5 text-left text-sm hover:bg-black/5 dark:hover:bg-white/5"
                              style={{ color: 'var(--color-text-primary)', backgroundColor: agent.enabled ? 'transparent' : 'var(--color-bg-secondary)' }}
                              type="button"
                            >
                              <div className="truncate font-medium">@{agent.name}</div>
                              <div className="truncate text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                                {agent.id.startsWith('builtin-mcp-') ? t('agentCatalog.type.mcp') :
                                  agent.id.startsWith('builtin-skill-') ? t('agentCatalog.type.skill') :
                                    t('agentCatalog.type.agent')}
                                {!agent.enabled && ` · ${t('common.disabled')}`}
                              </div>
                            </button>
                          ))}
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </>
          )}
        </div>
      )}

      {showCommandMenu && (
        <div
          className="composer-popover glass-surface absolute left-10 bottom-full mb-2 w-80 max-h-80 overflow-auto rounded-md p-1 shadow-dropdown"
          style={{
            borderColor: 'var(--color-border)',
            zIndex: 30,
          }}
        >
          <div className="px-2 py-1 text-[11px] font-medium uppercase" style={{ color: 'var(--color-text-secondary)' }}>
            {t('input.builtInCommands')}
          </div>
          {commandMatches.length === 0 ? (
            <div className="px-2 py-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('input.noMatchingCommands')}
            </div>
          ) : commandMatches.map((command, index) => (
            <button
              key={command.id}
              onClick={() => selectBuiltinCommand(command)}
              onMouseEnter={() => setSelectedCommandIndex(index)}
              className="w-full rounded-md px-2 py-2 text-left text-sm"
              style={{
                color: 'var(--color-text-primary)',
                backgroundColor: index === selectedCommandIndex ? 'var(--hover-bg)' : 'transparent',
              }}
              type="button"
            >
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium">/{command.id}</span>
                <span className="text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>{command.category}</span>
              </div>
              <div className="truncate text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {command.description}
              </div>
            </button>
          ))}
          {templates.length > 0 && (
            <div className="mt-1 border-t pt-1" style={{ borderColor: 'var(--color-border)' }}>
              <div className="px-2 py-1 text-[11px] font-medium uppercase" style={{ color: 'var(--color-text-secondary)' }}>
                {t('input.promptTemplates')}
              </div>
              {templates.map((template) => (
              <button
                key={template.id}
                onClick={() => insertCommand(template)}
                className="w-full text-left px-2 py-2 rounded-md text-sm hover:bg-black/5 dark:hover:bg-white/5"
                style={{ color: 'var(--color-text-primary)' }}
                type="button"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium">/{template.id}</span>
                  <span className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{template.category}</span>
                </div>
                <div className="text-xs truncate" style={{ color: 'var(--color-text-secondary)' }}>
                  {template.description || template.name}
                </div>
              </button>
              ))}
            </div>
          )}
        </div>
      )}
      </div>
    </div>
  );
}

function buildMessageContent(content: string, attachments: AttachedFile[]): string {
  if (attachments.length === 0) return content;

  const attachmentLabel = translate(useConfigStore.getState().config?.language, 'input.attachment');
  const attachmentBlocks = attachments.map((file) => (file.kind === 'image' || file.kind === 'audio')
    ? `\n\n![${file.name.replace(/[\]\r\n]/g,'_')}](${file.content})`
    : file.kind === 'url' ? `\n\n${file.content}` : (
    `\n\n[${attachmentLabel}: ${file.name}${file.path ? ` | ${file.path}` : ''}]\n\`\`\`\n${file.content}\n\`\`\``
  ));
  return `${content || translate(useConfigStore.getState().config?.language, 'input.continueFromAttachment')}${attachmentBlocks.join('')}`;
}

async function readAttachmentViaBackend(file: File, sessionId?: string): Promise<AttachedFile> {
  const path = getNativeFilePath(file);
  if (path) {
    return await invoke<AttachedFile>('read_text_attachment', { path, sessionId });
  }
  return {
    name: file.name,
    size: file.size,
    content: await file.text(),
  };
}

function getNativeFilePath(file: File): string | null {
  const candidate = file as File & { path?: string };
  return candidate.path || null;
}

function isLikelyTextFile(file: File): boolean {
  if (file.type.startsWith('text/')) return true;
  if (file.type === 'application/json') return true;
  return /\.(txt|md|json|toml|yaml|yml|rs|ts|tsx|js|jsx|css|html|xml|csv|log|py|go|java|c|cpp|h|hpp)$/i.test(file.name);
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}
