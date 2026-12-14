// BEGIN GENERATED HOST METHODS
export type HostMethod = "agents.list" | "chat.append" | "chat.cancel" | "chat.cards.list" | "chat.cards.remove" | "chat.cards.upsert" | "chat.copy" | "chat.create" | "chat.delete" | "chat.exportMarkdown" | "chat.get" | "chat.list" | "chat.messages" | "chat.rename" | "chat.send" | "chat.update" | "commands.list" | "commands.register" | "commands.remove" | "documents.open" | "extensions.enable" | "extensions.install" | "extensions.list" | "extensions.remove" | "host.describe" | "mcp.connect" | "mcp.disconnect" | "mcp.enable" | "mcp.install" | "mcp.list" | "mcp.prompts.get" | "mcp.prompts.list" | "mcp.reconnect" | "mcp.remove" | "mcp.resources.list" | "mcp.resources.read" | "mcp.resources.templates" | "navigation.external" | "navigation.open" | "pages.create" | "pages.list" | "pages.open" | "pages.remove" | "pluginSettings.read" | "pluginSettings.write" | "settings.describe" | "settings.patch" | "settings.read" | "skills.enable" | "skills.install" | "skills.list" | "skills.load" | "skills.remove" | "storage.compareAndSet" | "storage.get" | "storage.migrations.commit" | "storage.migrations.preview" | "storage.migrations.recover" | "storage.migrations.releaseBackup" | "storage.migrations.restoreBackup" | "storage.migrations.snapshot" | "storage.migrations.status" | "storage.readVersioned" | "storage.remove" | "storage.set" | "tasks.cancel" | "tasks.status" | "tools.call" | "tools.describe" | "tools.list" | "ui.settings" | "workspace.actions.list" | "workspace.actions.register" | "workspace.actions.remove" | "workspace.actions.resolve" | "workspace.current" | "workspace.open" | "workspace.panels.create" | "workspace.panels.list" | "workspace.panels.open" | "workspace.panels.remove" | "workspace.panels.rename";
export type HostScope = "host.agents.read" | "host.chat.append" | "host.chat.cancel" | "host.chat.cards.read" | "host.chat.cards.write" | "host.chat.delete" | "host.chat.export" | "host.chat.read" | "host.chat.send" | "host.chat.write" | "host.commands.manage" | "host.documents.read" | "host.extensions.manage" | "host.extensions.read" | "host.mcp.prompts.read" | "host.mcp.resources.read" | "host.navigation.external" | "host.navigation.open" | "host.pages" | "host.plugin.settings" | "host.security.manage" | "host.settings.read" | "host.settings.secrets" | "host.settings.write" | "host.storage.backup.delete" | "host.storage.migrate" | "host.storage.read" | "host.storage.write" | "host.tools.execute" | "host.tools.read" | "host.ui.settings" | "host.workspace.contribute" | "host.workspace.open" | "host.workspace.read";
export type HostErrorCode = "plugin.permission_expired" | "plugin.permission_denied" | "plugin.permission_required" | "plugin.context_changed" | "plugin.timeout" | "plugin.cancelled" | "plugin.conflict" | "plugin.limit_exceeded" | "plugin.unavailable" | "plugin.invalid_request" | "plugin.internal" | "plugin.disposed";
export type HostTaskStatus = "queued" | "running" | "cancellation_requested" | "completed" | "failed" | "cancelled_or_outcome_unknown" | "completed_result_unavailable" | "failed_result_unavailable" | "outcome_unknown";
export type HostTaskCancelStatus = "cancelled_before_start" | "cancellation_requested" | "completed" | "failed" | "cancelled_or_outcome_unknown" | "completed_result_unavailable";
// END GENERATED HOST METHODS
// BEGIN GENERATED TOOL TYPES
export type HostJsonValue = null|boolean|number|string|HostJsonValue[]|{[key:string]:HostJsonValue};
export type HostToolListParams = Record<string,never>;
export interface HostToolCallParams {sessionId:string;name:string;input?:Record<string,unknown>}
export interface HostToolDefinition {name:string;description:string;input_schema:HostJsonValue;title?:string;output_schema?:HostJsonValue}
export interface HostToolsDescription {complete:boolean;discoveryState:'connected_catalog'|'on_demand_servers_not_discovered';servers:HostMcpServer[];listMethod:'tools.list';discoverMethod:'mcp.connect'}
// END GENERATED TOOL TYPES
export interface HostStorageMigrationStatus {current_version:number;target_version:number;revision:string;pending:boolean;backup_available:boolean;migration_required:boolean}
export interface HostStorageMigrationPreview {revision:string;pending:boolean;backup_available:boolean;keys:string[];from_version:number;to_version:number;journal_id:string|null}
export type HostStorageMigrationChange = {key:string} & ({remove:true;value?:never}|{value:HostJsonValue;remove?:false});
export interface HostStorageMigrationRequest {expectedRevision:string;fromVersion:number;toVersion:number;changes:HostStorageMigrationChange[]}
export interface HostStorageMigrations {
 status():HostRequest<HostStorageMigrationStatus>;
 preview():HostRequest<HostStorageMigrationPreview>;
 snapshot(keys:string[]):HostRequest<HostStorageMigrationSnapshot>;
 commit(request:HostStorageMigrationRequest):HostRequest<HostStorageMigrationStatus>;
 recover(preview:HostStorageMigrationPreview,options:{confirm:true}):HostRequest<HostStorageMigrationStatus>;
 /** Explicit schema/data downgrade; preserves the backup and rejects any intervening writer. */
 restoreBackup(preview:HostStorageMigrationPreview,options:{confirm:true}):HostRequest<HostStorageMigrationStatus>;
 releaseBackup(preview:HostStorageMigrationPreview,options:{confirm:true}):HostRequest<null>;
}
export interface HostErrorDTO {code:HostErrorCode;message:string;retryable:boolean;outcomeUnknown:boolean;requestId:string|null}
export interface HostError extends Error,HostErrorDTO {readonly name:'HostError';readonly code:HostErrorCode;readonly message:string;readonly retryable:boolean;readonly outcomeUnknown:boolean;readonly requestId:string|null}
export interface HostErrorConstructor {new(error:HostErrorDTO,requestId?:string|null):HostError;readonly prototype:HostError}
export type HostPermissionScope = HostScope;
export type HostLegacyPermissionScope = 'host.chat' | 'host.tools' | 'host.storage';
export type ExtensionKind = 'plugin' | 'skill' | 'mcp';
// BEGIN GENERATED CHAT TYPES
export interface HostSession {id:string;title:string;created_at:string;updated_at:string;agent:string|null;status:string;message_count:number;working_directory:string|null}
export interface HostChatToolResult {tool_use_id:string|null;tool_name:string;result:HostJsonValue;success:boolean;error:string|null;status:string|null;input:HostJsonValue;progress:string[];images:string[]}
export type HostChatProcessItem = {type:'text';text:string}|{type:'tool';tool:HostChatToolResult};
export interface HostChatMessage {id:string;role:string;content:string;timestamp:number;status:string;thinking:string|null;process_items:HostChatProcessItem[];tool_use:HostChatToolResult|null;tool_uses:HostChatToolResult[];source?:string}
// END GENERATED CHAT TYPES
export interface HostMcpPromptResult {description?:string;messages:Array<{role:'user'|'assistant';content:{type:string;[key:string]:unknown};[key:string]:unknown}>;[key:string]:unknown}
export interface HostSkill {id:string;name:string;description:string;enabled:boolean;source:string|null;source_file:string|null}
// BEGIN GENERATED MCP MANAGEMENT TYPES
export type HostMcpListParams = Record<string,never>;
export interface HostMcpServerParams {id:string}
export interface HostMcpResourceReadParams extends HostMcpServerParams {uri:string}
export interface HostMcpPromptGetParams extends HostMcpServerParams {name:string;arguments?:Record<string,string>}
export interface HostMcpResource {uri:string;name:string;mimeType:string|null;description:string|null}
export interface HostMcpResourceTemplate {uriTemplate:string;name:string;mimeType:string|null;description:string}
export interface HostMcpResourceContent {uri:string;mimeType:string|null;text:string|null;blob:string|null}
export interface HostMcpPromptDefinition {name:string;description:string;arguments:Array<{name:string;description:string;required:boolean}>}
export interface HostMcpServer {id:string;name:string;status:string;type:string;source_path:string|null;detail:null;command:null;url:null;disabled:boolean;tool_count:number|null;resource_count:number|null}
// END GENERATED MCP MANAGEMENT TYPES
export interface HostSkillContextBinding {schema_version:number;name:string;catalog_revision:string;expanded_content_revision?:string|null}
export interface HostToolContextEffects {
 /** Returned effects have not been applied to the chat or its permissions. */
 applied:false;
 modelMessages:Array<{role:'user'|'assistant'|'system';content:unknown[];isMeta:boolean;skillContext:HostSkillContextBinding[]}>;
 allowedTools:string[];
 model:string|null;
 effort:string|number|null;
}
export interface HostToolResult {structuredOutput:HostJsonValue;content:string;isError:boolean;toolUseId:string;requiresContextApplication:boolean;contextEffects:HostToolContextEffects}
export interface HostExtension {
 preflight:HostPreflightReport|null;hostPermissions:HostExtensionPermissionSummary|null;readiness:string;id:string;name:string;description:string;kind:ExtensionKind;origin:string;version:string|null;enabled:boolean;toggleSupported:boolean;manageSupported:boolean;runtimeId:string;source:string|null;detail:string|null;tags:string[];categories:string[];status:string;children:HostExtension[];capabilities:string[];ui:HostJsonValue;iconUrl:string|null;iconCustomized:boolean;
}
/** The owning package is the management identity for installed Skill/MCP contributions. */
export interface HostInstallationResult {
 result:string;packageId:string|null;ownerPackageId:string|null;package:HostExtension|null;applyBoundary:'next_query';
}
export type HostWorkspaceTarget =
 | {type:'pdf'|'file';path:string}
 | {type:'url';url:string;mode?:'workspace'|'external'}
 | {type:'chat';sessionId:string}
 | {type:'tool';name:string;input:Record<string,unknown>}
 | {type:'settings';tab:HostSettingsTab}
 | {type:'plugin'};
export interface HostWorkspaceAction {id:string;title:string;description?:string;target:HostWorkspaceTarget}
/** Declarative native workflow. Names omit the leading slash; JavaScript callbacks are unsupported. */
export interface HostCommandDefinition {name:string;content:string;description?:string;activateMcp?:string[]}
export interface HostRegisteredCommand {definition:{name:string;content:string;description:string;activateMcp:string[]};revision:string}
export interface HostTaskReceipt {requestId:string;method:HostMethod;status:HostTaskStatus;persistent?:boolean;resultAvailable?:boolean;outcomeUnknown?:boolean;sessionId?:string|null;result?:unknown;error?:HostErrorDTO|null}
export interface HostRequest<T> extends Promise<T> {readonly requestId:string}
export interface HostTaskOriginalRequest {method:Exclude<HostMethod,'tasks.status'|'tasks.cancel'|'host.describe'>;params?:Record<string,unknown>}
export interface HostTaskStatusParams {requestId:string;originalRequest?:HostTaskOriginalRequest}
export interface HostTaskCancelParams {requestId:string}
export interface HostTaskCancelResult {requestId:string;status:HostTaskCancelStatus;persistent?:boolean}
export interface HostVersionedValue<T=unknown> {value:T|null;exists:boolean;revision:string}
export interface HostCompareAndSetResult {applied:boolean;revision:string;exists:boolean}
export interface HostSettingField {path:string;type:'array'|'boolean'|'number'|'nullable'|'string';sensitive:boolean;securityManaged:boolean;requiredWriteScopes:HostScope[];scopes:Array<'user'|'workspace'>;application:'restart'|'next_query'}
export type HostCleanup = (()=>void|Promise<void>) | {dispose():void|Promise<void>};
export interface HostDisposableScope {
 readonly disposed:boolean;
 /** Returns a function that unregisters the cleanup without executing it. */
 add(cleanup:HostCleanup):()=>void;
 dispose():Promise<void>;
}
export interface HostLifecycle extends HostDisposableScope {
 readonly signal:AbortSignal;
 onDispose(cleanup:HostCleanup):()=>void;
 createScope():HostDisposableScope;
}
// BEGIN GENERATED CONTRIBUTION TYPES
export interface HostPanelInput {id:string;title:string;html:string}
export interface HostCardInput {id:string;title:string;body:string;html?:string|null;panelId?:string|null}
export interface HostCardEntry {id:string;title:string;body:string;html:string|null;panelId:string|null}
export interface HostContributionOwnership {pluginId:string;sessionId:string;workspace:string;revision:string}
export type HostOwnedPanel = HostPanelInput & HostContributionOwnership;
export type HostOwnedCard = HostCardEntry & HostContributionOwnership;
// END GENERATED CONTRIBUTION TYPES
// BEGIN GENERATED WORKSPACE RESOURCE TYPES
export type HostSettingsTab = 'general'|'appearance'|'api'|'language'|'plugins'|'permissions'|'security'|'agents'|'prompts'|'memory'|'cache'|'usage';
export interface HostRegisteredWorkspaceAction extends HostWorkspaceAction {description:string;pluginId:string;workspace:string;revision:string}
export interface HostDocumentOpenParams {path:string;kind?:'pdf'|'file';sessionId?:string|null}
export interface HostDocumentOpenResult {path:string;kind:'pdf'|'image'|'markdown'|'html'|'code';revision:string;sessionId:string}
export interface HostNavigationParams {url:string;mode?:'workspace'|'external'}
export interface HostNavigationResult {url:string;mode:'workspace'|'external';workspace:string}
// END GENERATED WORKSPACE RESOURCE TYPES
// BEGIN GENERATED EXTENSION TYPES
export interface HostPreflightCheck {code:string;status:string;message:string;remediation:string|null}
export interface HostPreflightReport {ready:boolean;checks:HostPreflightCheck[]}
export interface HostExtensionPermissionSummary {declaredScopes:number;blanketGrants:number;customRules:number}
export interface HostExtensionCatalog {items:HostExtension[];diagnostics:string[]}
export interface HostExtensionInstallParams {source:string;kind?:ExtensionKind;id?:string}
export interface HostComponentInstallParams {source:string;id?:string}
export type HostExtensionRemoval = {result:string}|{removed:string;backup:string};
export interface HostLoadedSkill {id:string;content:string;source:string|null}
export interface HostAgent {id:string;name:string;model:string;system_prompt:string;enabled:boolean}
// END GENERATED EXTENSION TYPES
export interface PoemHostApi {
 readonly apiVersion:1;
 readonly HostError:HostErrorConstructor;
 readonly lifecycle:HostLifecycle;
 readonly context:Readonly<{sessionId?:string;placement?:string}>;
 /** Discover current capabilities and authorization; this grants no access. */
 describe():HostRequest<HostDescription>;
 assets:{url(path:string):string;text(path:string):Promise<string>};
 pages:{create(page:HostPluginPageInput):HostRequest<HostPluginPageSummary>;list():HostRequest<HostPluginPageSummary[]>;open(id:string):HostRequest<HostPluginPageId>;remove(id:string):HostRequest<null>};
 // BEGIN GENERATED MCP MANAGEMENT CALLS
 call(method:'mcp.list',params?:HostMcpListParams):HostRequest<HostMcpServer[]>;
 call(method:'mcp.connect'|'mcp.disconnect'|'mcp.reconnect',params:HostMcpServerParams):HostRequest<HostMcpServer[]>;
 call(method:'mcp.resources.list',params:HostMcpServerParams):HostRequest<HostMcpResource[]>;
 call(method:'mcp.resources.templates',params:HostMcpServerParams):HostRequest<HostMcpResourceTemplate[]>;
 call(method:'mcp.resources.read',params:HostMcpResourceReadParams):HostRequest<HostMcpResourceContent[]>;
 call(method:'mcp.prompts.list',params:HostMcpServerParams):HostRequest<HostMcpPromptDefinition[]>;
 call(method:'mcp.prompts.get',params:HostMcpPromptGetParams):HostRequest<HostMcpPromptResult>;
 // END GENERATED MCP MANAGEMENT CALLS
 // BEGIN GENERATED TOOL CALLS
 call(method:'tools.list',params?:HostToolListParams):HostRequest<HostToolDefinition[]>;
 call(method:'tools.describe',params?:HostToolListParams):HostRequest<HostToolsDescription>;
 call(method:'tools.list'|'tools.describe',params?:HostToolListParams):HostRequest<HostToolDefinition[]|HostToolsDescription>;
 call(method:'tools.call',params:HostToolCallParams):HostRequest<HostToolResult>;
 // END GENERATED TOOL CALLS
 // BEGIN GENERATED STORAGE CALLS
 call(method:'storage.get',params:HostStorageKeyParams):HostRequest<HostJsonValue>;
 call(method:'storage.readVersioned',params:HostStorageKeyParams):HostRequest<HostVersionedValue<HostJsonValue>>;
 call(method:'storage.set',params:HostStorageSetParams):HostRequest<null>;
 call(method:'storage.remove',params:HostStorageKeyParams):HostRequest<null>;
 call(method:'storage.compareAndSet',params:HostStorageCasParams):HostRequest<HostCompareAndSetResult>;
 // END GENERATED STORAGE CALLS
 // BEGIN GENERATED MIGRATION CALLS
 call(method:'storage.migrations.status',params?:Record<string,never>):HostRequest<HostStorageMigrationStatus>;
 call(method:'storage.migrations.preview',params?:Record<string,never>):HostRequest<HostStorageMigrationPreview>;
 call(method:'storage.migrations.snapshot',params:{keys:string[]}):HostRequest<HostStorageMigrationSnapshot>;
 call(method:'storage.migrations.commit',params:HostStorageMigrationRequest):HostRequest<HostStorageMigrationStatus>;
 call(method:'storage.migrations.recover'|'storage.migrations.restoreBackup',params:HostStorageMigrationRecoveryParams):HostRequest<HostStorageMigrationStatus>;
 call(method:'storage.migrations.releaseBackup',params:HostStorageMigrationRecoveryParams):HostRequest<null>;
 // END GENERATED MIGRATION CALLS
 // BEGIN GENERATED PAGE CALLS
 call(method:'pages.list',params?:Record<string,never>):HostRequest<HostPluginPageSummary[]>;
 call(method:'pages.create',params:HostPluginPageInput):HostRequest<HostPluginPageSummary>;
 call(method:'pages.open',params:HostPluginPageId):HostRequest<HostPluginPageId>;
 call(method:'pages.remove',params:HostPluginPageId):HostRequest<null>;
 // END GENERATED PAGE CALLS
 // BEGIN GENERATED CHAT CALLS
 call(method:'chat.list',params?:Record<string,never>):HostRequest<HostSession[]>;
 call(method:'chat.create',params?:{title?:string|null}):HostRequest<HostSession>;
 call(method:'chat.get',params:{sessionId:string}):HostRequest<HostSession>;
 call(method:'chat.messages',params:{sessionId:string}):HostRequest<HostChatMessage[]>;
 call(method:'chat.rename',params:{sessionId:string;title:string}):HostRequest<null>;
 call(method:'chat.cancel'|'chat.delete',params:{sessionId:string}):HostRequest<null>;
 call(method:'chat.copy'|'chat.exportMarkdown',params:{sessionId:string}):HostRequest<{markdown:string}>;
 call(method:'chat.send',params:{sessionId:string;prompt:string;model?:string;apiProfileId?:string}):HostRequest<{content:string;sessionId:string;status:'completed'}>;
 call(method:'chat.append',params:{sessionId:string;text:string;tools?:Array<{name:string;input?:HostJsonValue;result?:HostJsonValue;success?:boolean}>}):HostRequest<{messageId:string;sessionId:string}>;
 call(method:'chat.update',params:{sessionId:string;messageId:string;text:string;done?:boolean;tools?:Array<{name:string;input?:HostJsonValue;result?:HostJsonValue;success?:boolean}>}):HostRequest<{messageId:string;sessionId:string}>;
 call(method:'workspace.current',params?:Record<string,never>):HostRequest<{directory:string;sessionId:string|null}>;
 call(method:'workspace.open',params:{sessionId:string}):HostRequest<{id:string}>;
 // END GENERATED CHAT CALLS
 // BEGIN GENERATED COMMAND CALLS
 call(method:'commands.register',params:HostCommandDefinition & {expectedRevision?:string}):HostRequest<HostRegisteredCommand>;
 call(method:'commands.list',params?:Record<string,never>):HostRequest<HostRegisteredCommand[]>;
 call(method:'commands.remove',params:{name:string;expectedRevision:string}):HostRequest<null>;
 // END GENERATED COMMAND CALLS
 // BEGIN GENERATED CONTRIBUTION CALLS
 call(method:'workspace.panels.create',params:HostPanelInput & {sessionId:string}):HostRequest<HostOwnedPanel>;
 call(method:'workspace.panels.list',params:{sessionId:string}):HostRequest<HostPanelInput[]>;
 call(method:'workspace.panels.open',params:{sessionId:string;id:string}):HostRequest<{id:string;title:string;sessionId:string}>;
 call(method:'workspace.panels.rename',params:{sessionId:string;id:string;title:string}):HostRequest<HostOwnedPanel>;
 call(method:'workspace.panels.remove',params:{sessionId:string;id:string}):HostRequest<HostOwnedPanel>;
 call(method:'chat.cards.upsert',params:HostCardInput & {sessionId:string}):HostRequest<HostOwnedCard>;
 call(method:'chat.cards.list',params:{sessionId:string}):HostRequest<HostCardEntry[]>;
 call(method:'chat.cards.remove',params:{sessionId:string;id:string}):HostRequest<HostOwnedCard>;
 // END GENERATED CONTRIBUTION CALLS
 // BEGIN GENERATED WORKSPACE RESOURCE CALLS
 call(method:'workspace.actions.register',params:HostWorkspaceAction):HostRequest<HostRegisteredWorkspaceAction>;
 call(method:'workspace.actions.list',params?:Record<string,never>):HostRequest<HostRegisteredWorkspaceAction[]>;
 call(method:'workspace.actions.remove',params:{id:string}):HostRequest<null>;
 call(method:'workspace.actions.resolve',params:{id:string;revision:string}):HostRequest<HostRegisteredWorkspaceAction>;
 call(method:'documents.open',params:HostDocumentOpenParams):HostRequest<HostDocumentOpenResult>;
 call(method:'navigation.open'|'navigation.external',params:HostNavigationParams):HostRequest<HostNavigationResult>;
 call(method:'ui.settings',params:{tab:HostSettingsTab}):HostRequest<null>;
 // END GENERATED WORKSPACE RESOURCE CALLS
 // BEGIN GENERATED EXTENSION CALLS
 call(method:'extensions.list',params?:Record<string,never>):HostRequest<HostExtensionCatalog>;
 call(method:'skills.list',params?:Record<string,never>):HostRequest<HostSkill[]>;
 call(method:'agents.list',params?:Record<string,never>):HostRequest<HostAgent[]>;
 call(method:'skills.load',params:{id:string}):HostRequest<HostLoadedSkill>;
 call(method:'extensions.install',params:HostExtensionInstallParams):HostRequest<HostInstallationResult>;
 call(method:'extensions.remove',params:{kind:ExtensionKind;id:string}):HostRequest<HostExtensionRemoval>;
 call(method:'extensions.enable',params:{kind:ExtensionKind;id:string;enabled:boolean}):HostRequest<null>;
 call(method:'skills.install'|'mcp.install',params:HostComponentInstallParams):HostRequest<HostInstallationResult>;
 call(method:'skills.remove'|'mcp.remove',params:{id:string}):HostRequest<HostExtensionRemoval>;
 call(method:'skills.enable'|'mcp.enable',params:{id:string;enabled:boolean}):HostRequest<null>;
 // END GENERATED EXTENSION CALLS
 call(method:'settings.read',params?:HostSettingsReadParams):HostRequest<HostSettingsReadResult>;
 call(method:'settings.describe',params?:HostSettingsDescribeParams):HostRequest<HostSettingsDescribeResult>;
 call(method:'settings.patch',params:HostSettingsPatchParams):HostRequest<HostSettingsPatchResult>;
 call(method:'tasks.status',params:HostTaskStatusParams):HostRequest<HostTaskReceipt>;
 call(method:'tasks.cancel',params:HostTaskCancelParams):HostRequest<HostTaskCancelResult>;
 call<T=unknown>(method:Exclude<HostMethod,'agents.list'|'chat.cancel'|'chat.cards.list'|'chat.cards.remove'|'chat.cards.upsert'|'chat.copy'|'chat.create'|'chat.delete'|'chat.exportMarkdown'|'chat.get'|'chat.list'|'chat.messages'|'chat.rename'|'chat.send'|'commands.list'|'commands.register'|'commands.remove'|'documents.open'|'extensions.enable'|'extensions.install'|'extensions.list'|'extensions.remove'|'mcp.connect'|'mcp.disconnect'|'mcp.enable'|'mcp.install'|'mcp.list'|'mcp.prompts.get'|'mcp.prompts.list'|'mcp.reconnect'|'mcp.remove'|'mcp.resources.list'|'mcp.resources.read'|'mcp.resources.templates'|'navigation.external'|'navigation.open'|'pages.create'|'pages.list'|'pages.open'|'pages.remove'|'settings.describe'|'settings.patch'|'settings.read'|'skills.enable'|'skills.install'|'skills.list'|'skills.load'|'skills.remove'|'storage.compareAndSet'|'storage.get'|'storage.migrations.commit'|'storage.migrations.preview'|'storage.migrations.recover'|'storage.migrations.releaseBackup'|'storage.migrations.restoreBackup'|'storage.migrations.snapshot'|'storage.migrations.status'|'storage.readVersioned'|'storage.remove'|'storage.set'|'tasks.cancel'|'tasks.status'|'tools.call'|'tools.describe'|'tools.list'|'ui.settings'|'workspace.actions.list'|'workspace.actions.register'|'workspace.actions.remove'|'workspace.actions.resolve'|'workspace.current'|'workspace.open'|'workspace.panels.create'|'workspace.panels.list'|'workspace.panels.open'|'workspace.panels.remove'|'workspace.panels.rename'>,params?:Record<string,unknown>):HostRequest<T>;
 tasks:{status(requestId:string,originalRequest?:HostTaskOriginalRequest):HostRequest<HostTaskReceipt>;cancel(requestId:string):HostRequest<HostTaskCancelResult>};
 storage:{migrations:HostStorageMigrations;get<T=unknown>(key:string):Promise<T|null>;readVersioned<T=unknown>(key:string):Promise<HostVersionedValue<T>>;compareAndSet(key:string,expectedRevision:string,value:unknown):HostRequest<HostCompareAndSetResult>;compareAndRemove(key:string,expectedRevision:string):HostRequest<HostCompareAndSetResult>;set(key:string,value:unknown):Promise<void>;remove(key:string):Promise<void>};
 pluginSettings:{read():HostRequest<HostPluginSettingsReadResult>;write(values:Record<string,boolean|number|string>):HostRequest<HostPluginSettingsWriteResult>};
 settings:{describe(options?:HostSettingsDescribeParams):Promise<HostSettingsDescribeResult>;read(options?:HostSettingsReadParams):Promise<HostSettingsReadResult>;patch(updates:Record<string,unknown>,scope?:'user'|'workspace'):HostRequest<HostSettingsPatchResult>};
 skills:{list():HostRequest<HostSkill[]>;load(id:string):HostRequest<HostLoadedSkill>;install(source:string,id?:string):HostRequest<HostInstallationResult>;remove(id:string):HostRequest<HostExtensionRemoval>;enable(id:string,enabled:boolean):HostRequest<null>};
 mcp:{resources:{list(id:string):HostRequest<HostMcpResource[]>;templates(id:string):HostRequest<HostMcpResourceTemplate[]>;read(id:string,uri:string):HostRequest<HostMcpResourceContent[]>};prompts:{list(id:string):HostRequest<HostMcpPromptDefinition[]>;get(id:string,name:string,args?:Record<string,string>):HostRequest<HostMcpPromptResult>};authenticate(sessionId:string,id:string):Promise<HostToolResult>;list():HostRequest<HostMcpServer[]>;install(source:string,id?:string):HostRequest<HostInstallationResult>;remove(id:string):Promise<unknown>;enable(id:string,enabled:boolean):Promise<void>;connect(id:string):HostRequest<HostMcpServer[]>;disconnect(id:string):HostRequest<HostMcpServer[]>;reconnect(id:string):HostRequest<HostMcpServer[]>};
 extensions:{list():HostRequest<HostExtensionCatalog>;install(source:string,options?:Omit<HostExtensionInstallParams,'source'>):HostRequest<HostInstallationResult>;remove(kind:ExtensionKind,id:string):HostRequest<HostExtensionRemoval>;enable(kind:ExtensionKind,id:string,enabled:boolean):HostRequest<null>};
 /** run uses the native Agent tool and requires host.tools.execute, including native tool approval. */
 agents:{list():HostRequest<HostAgent[]>;run(sessionId:string,agentId:string,prompt:string,options?:{description?:string;model?:string;run_in_background?:boolean}):HostRequest<HostToolResult>};
 documents:{open(path:string,options?:Omit<HostDocumentOpenParams,'path'>):HostRequest<HostDocumentOpenResult>};
 navigation:{open(url:string,mode?:'workspace'|'external'):HostRequest<HostNavigationResult>};
 /** Definitions are bound to this plugin source, content and workspace. Create without a revision; update/remove require the current revision. */
 commands:{register(definition:HostCommandDefinition,expectedRevision?:string):HostRequest<HostRegisteredCommand>;list():HostRequest<HostRegisteredCommand[]>;remove(name:string,expectedRevision:string):HostRequest<null>};
 workspace:{panels:{create(sessionId:string,panel:HostPanelInput):HostRequest<HostOwnedPanel>;list(sessionId:string):HostRequest<HostPanelInput[]>;open(sessionId:string,id:string):HostRequest<{id:string;title:string;sessionId:string}>;rename(sessionId:string,id:string,title:string):HostRequest<HostOwnedPanel>;remove(sessionId:string,id:string):HostRequest<HostOwnedPanel>};current():Promise<{directory:string;sessionId:string|null}>;open(sessionId:string):HostRequest<{id:string}>;actions:{register(action:HostWorkspaceAction):HostRequest<HostRegisteredWorkspaceAction>;list():HostRequest<HostRegisteredWorkspaceAction[]>;remove(id:string):HostRequest<null>}};
 /** Explicit create/rename titles must be non-blank and at most 200 Unicode code points. Omit create title for the host default. */
 chat:{cards:{upsert(sessionId:string,card:HostCardInput):HostRequest<HostOwnedCard>;list(sessionId:string):HostRequest<HostCardEntry[]>;remove(sessionId:string,id:string):HostRequest<HostOwnedCard>};exportMarkdown(sessionId:string):Promise<{markdown:string}>;copy(sessionId:string):Promise<{markdown:string}>;delete(sessionId:string):HostRequest<null>;create(title?:string|null):HostRequest<HostSession>;get(sessionId:string):Promise<HostSession>;rename(sessionId:string,title:string):HostRequest<null>;list():Promise<HostSession[]>;messages(sessionId:string):HostRequest<HostChatMessage[]>;send(sessionId:string,prompt:string,options?:{apiProfileId?:string;model?:string}):HostRequest<{content:string;sessionId:string;status:"completed"}>;cancel(sessionId:string):HostRequest<null>;open(sessionId:string):HostRequest<{id:string}>};
 tools:{describe():HostRequest<HostToolsDescription>;list():HostRequest<HostToolDefinition[]>;call(sessionId:string,name:string,input?:Record<string,unknown>):HostRequest<HostToolResult>};
 /** Requires host.ui.settings; opening a settings page does not grant configuration read/write. */
 openSettings(tab:HostSettingsTab):HostRequest<null>;
 /** Generic SDK events only; no implicit chat/query-event stream. Use chat.messages (host.chat.read) or the chat.send Promise. */
 on(listener:(event:string,data:unknown)=>void):()=>void;
}

export interface HostDescription {pageLimits:{maxPages:number;maxHtmlUtf8Bytes:number;maxTitleCharacters:number;maxCombinedEncodedBytes:number;sharedWithPluginStorageQuota:true};apiVersion:number;hostVersion:string;buildId:string|null;storageSchemaVersion:number|null;storageLimits:{maxValueBytes:number;maxNamespaceBytes:number;maxKeys:number;maxGlobalBytes:number;maxNamespaces:number;quotaScope:"app_data";automaticBusinessDataEviction:false;versionedReads:true;compareAndSet:true;maxRevisionMetadataBytes:number};hostCapabilities:string[];taskAdmission:{persistent:boolean;windowMs:number;requestIdFormat:string;payloadsPersisted:boolean;maxActivePrincipals:number;maxGlobalShards:number;maxGlobalReservedBytes:number;quotaScope:"app_data";reclamation:"expired_shards_on_admission_pressure"};pluginId:string;requested:string[];unsupportedPermissions?:string[];granted:HostScope[];workspace:string;revision:string;methods:HostMethod[];supportedMcpProtocols:string[];mcpCatalogLimits:{maxPages:number;maxItems:number;maxJsonBytes:number;maxCursorBytes:number;scope:"single_catalog_listing"};runtimeSecurity:{page:string;nativeProcesses:string;osSandbox:boolean;stdioProcessLifetime:'windows_job_before_resume'|'direct_child';nativeStartup:string};permissionMigration:{schemaVersion:2;legacyScopes:string[];requiresFreshConsent:boolean;legacyAllowPolicy:"discarded_not_inherited";legacyDenyPolicy:"retained_for_child_scopes";message:string};permissionSessionId:string;permissionLeases:{maxDurationSeconds:number;expiry:string;session:string};rules:Array<{scope:HostPermissionScope|HostLegacyPermissionScope;method:string;resource:string;resourceMatch?:'exact'|'glob';effect:'allow'|'deny';lease?:{issuedAt:number;expiresAt?:number|null;sessionId?:string|null}|null}>;permissionCatalog:Array<{scope:string;label:string;methods:HostMethod[];resources:string}>}
export interface HostSettingsDescribeParams {keys?:string[]}
export interface HostSettingsReadParams extends HostSettingsDescribeParams {includeSecrets?:boolean}
export interface HostSettingsPatchParams {updates:Record<string,unknown>;scope?:'user'|'workspace'}
/** Metadata can be absent when selecting concrete keys. Secrets require separate authorization. */
export interface HostSettingsReadResult {config:Record<string,unknown>;sources?:string[];workspace?:string;has_workspace_config?:boolean}
export interface HostSettingsDescribeResult {fields:HostSettingField[];actions:Array<'settings.read'|'settings.patch'|'ui.settings'>;arrayUpdates:'replace';runtimeApplication:'next_query';nativeProcessSandbox:'not_os_isolated'}
/** Values of the calling plugin's own settings file. */
export interface HostPluginSettingsReadResult {values:Record<string,boolean|number|string>}
/** application:'restart' — a plugin process reads its settings once, at start-up. */
export interface HostPluginSettingsWriteResult {values:Record<string,boolean|number|string>;application:'restart'}
export interface HostSettingsPatchResult {path:string;application:string}

declare global {interface Window {readonly PoemHost:PoemHostApi} const PoemHost:PoemHostApi;}




// BEGIN GENERATED STORAGE TYPES
export interface HostStorageKeyParams {key:string}
export interface HostStorageSetParams extends HostStorageKeyParams {value:HostJsonValue}
export type HostStorageCasParams=HostStorageKeyParams & {expectedRevision:string} & ({remove:true;value?:never}|{value:HostJsonValue;remove?:false});
// END GENERATED STORAGE TYPES

// BEGIN GENERATED MIGRATION TYPES
export interface HostStorageMigrationSnapshot {status:HostStorageMigrationStatus;values:Record<string,{exists:boolean;value:HostJsonValue;revision:string}>}
export interface HostStorageMigrationRecoveryParams {preview:Omit<HostStorageMigrationPreview,'journal_id'>&{journal_id?:string|null};confirm:true}
// END GENERATED MIGRATION TYPES

// BEGIN GENERATED PAGE TYPES
export interface HostPluginPageId {id:string}
export interface HostPluginPageSummary extends HostPluginPageId {title:string}
export interface HostPluginPageInput extends HostPluginPageSummary {html:string}
// END GENERATED PAGE TYPES
