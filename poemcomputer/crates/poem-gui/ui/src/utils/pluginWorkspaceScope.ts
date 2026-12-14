export interface PluginWorkspaceToken { readonly generation: number; readonly workspace: string }

/** Suppresses stale presentation only; committed host operations still notify
 * the global catalog even if the originating component is no longer mounted. */
export class PluginWorkspaceScope {
  private generation = 0;
  private active = true;
  constructor(private workspace: string) {}
  sync(workspace: string) {
    if (this.workspace !== workspace) { this.workspace = workspace; ++this.generation; }
  }
  mount() { this.active = true; }
  unmount() { this.active = false; ++this.generation; }
  capture(): PluginWorkspaceToken { return { generation: this.generation, workspace: this.workspace }; }
  isCurrent(token: PluginWorkspaceToken, liveWorkspace: string) {
    return this.active && token.generation === this.generation && token.workspace === this.workspace && token.workspace === liveWorkspace;
  }
}

/** An older completion/cancellation must not remove a replacement request. */
export function releaseOwnedPluginRequest(requests: Map<string, string>, key: string, requestId: string) {
  if (requests.get(key) !== requestId) return false;
  requests.delete(key);
  return true;
}
