import type {PoemHostApi,HostRequest,HostOwnedCard} from '../crates/poem-plugins/sdk/poem-host';
declare const host:PoemHostApi;
const card:HostRequest<HostOwnedCard>=host.chat.cards.upsert('s',{id:'c',title:'C',body:'B',html:null,panelId:null});
const opened:HostRequest<{id:string;title:string;sessionId:string}>=host.call('workspace.panels.open',{sessionId:'s',id:'p'});
// @ts-expect-error Required session ownership
host.call('chat.cards.list',{});
// @ts-expect-error Closed card field types
host.call('chat.cards.upsert',{sessionId:'s',id:'c',title:'C',body:'B',html:42});
// @ts-expect-error Missing HTML
host.workspace.panels.create('s',{id:'p',title:'P'});
// @ts-expect-error Panel-open public projection omits HTML
opened.then(result=>result.html);
