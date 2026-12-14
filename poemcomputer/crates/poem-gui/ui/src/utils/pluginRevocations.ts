/** Presentation invalidation only. Native request authorization remains authoritative. */
export class PluginRevocations {
  private all = false;
  private denied = new Set<string>();
  private allowed = new Set<string>();
  revoke(pluginId: string) {
    if (pluginId === '*') { this.all = true; this.denied.clear(); this.allowed.clear(); }
    else { this.denied.add(pluginId); this.allowed.delete(pluginId); }
  }
  allow(pluginId: string) {
    if (pluginId === '*') this.reset();
    else { this.denied.delete(pluginId); if (this.all) this.allowed.add(pluginId); }
  }
  isBlocked(pluginId: string) { return this.denied.has(pluginId) || (this.all && !this.allowed.has(pluginId)); }
  reset() { this.all = false; this.denied.clear(); this.allowed.clear(); }
}
