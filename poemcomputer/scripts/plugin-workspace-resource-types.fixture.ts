import type {PoemHostApi,HostRequest,HostRegisteredWorkspaceAction,HostNavigationResult} from '../crates/poem-plugins/sdk/poem-host';
declare const host:PoemHostApi;
const action:HostRequest<HostRegisteredWorkspaceAction>=host.workspace.actions.register({id:'a',title:'A',target:{type:'settings',tab:'api'}});
const nav:HostRequest<HostNavigationResult>=host.call('navigation.external',{url:'https://example.test',mode:'workspace'});
host.documents.open('file.md',{sessionId:null,kind:'file'});
// @ts-expect-error Exact settings tabs
host.openSettings('invalid');
// @ts-expect-error Resolve requires revision
host.call('workspace.actions.resolve',{id:'a'});
// @ts-expect-error Tools require object input
host.call('workspace.actions.register',{id:'a',title:'A',target:{type:'tool',name:'Read',input:[]}});
// @ts-expect-error Projected document contains no content
host.documents.open('file.md').then(result=>result.content);
// @ts-expect-error Closed document params
host.call('documents.open',{path:'file.md',extra:true});
