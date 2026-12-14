import type {PoemHostApi,HostChatMessage,HostRequest,HostSession} from '../crates/poem-plugins/sdk/poem-host';
declare const host: PoemHostApi;
const messages: HostRequest<HostChatMessage[]> = host.call('chat.messages',{sessionId:'s'});
const sessions: HostRequest<HostSession[]> = host.call('chat.list');
const opened: HostRequest<{id:string}> = host.chat.open('s');
host.call('commands.list');
// @ts-expect-error model must be a string; generic fallback must not bypass overloads
host.call('chat.send',{sessionId:'s',prompt:'Hello',model:42});
// @ts-expect-error command removal needs the current revision
host.call('commands.remove',{name:'office'});
// @ts-expect-error workspace.open returns an id rather than void
const wrong: Promise<void> = host.workspace.open('s');
