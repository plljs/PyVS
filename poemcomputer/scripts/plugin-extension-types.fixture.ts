import type {PoemHostApi,HostRequest,HostExtensionCatalog,HostLoadedSkill,HostAgent,HostExtensionRemoval} from '../crates/poem-plugins/sdk/poem-host';
declare const host:PoemHostApi;
const catalog:HostRequest<HostExtensionCatalog>=host.extensions.list();
const skill:HostRequest<HostLoadedSkill>=host.skills.load('skill');
const agents:HostRequest<HostAgent[]>=host.agents.list();
const removal:HostRequest<HostExtensionRemoval>=host.call('mcp.remove',{id:'server'});
host.call('extensions.install',{source:'plugin.pvix'});
host.call('skills.install',{source:'skill-directory'});
// @ts-expect-error Required kind for non-alias removal
host.call('extensions.remove',{id:'plugin'});
// @ts-expect-error Boolean enable field
host.call('skills.enable',{id:'skill',enabled:'yes'});
// @ts-expect-error Alias kind is supplied by native normalization
host.call('mcp.install',{source:'mcp.json',id:'server',kind:'plugin'});
// @ts-expect-error Lists have no business fields
host.call('agents.list',{unknown:true});
// @ts-expect-error Loaded source may be null
skill.then(result=>result.source.toUpperCase());
