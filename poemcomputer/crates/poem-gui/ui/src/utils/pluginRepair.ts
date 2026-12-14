export interface PluginRepairPlan {
  canApply: boolean; reviewToken: string | null; repairId: string | null; reason: string | null;
  preview?: { records?: unknown[]; reasons?: string[] } | null;
  reapproval?: {
    generation: number; managementToken: string; previousReviewToken: string;
    changedAreas?: string[]; resumingApproved?: boolean;
    preview: { records?: unknown[]; reasons?: string[] };
  };
}
export interface PluginRepairResult { completed: true; repairId: string; historical?: boolean; journalCount: number; evidenceDirectory: string }
export interface PluginRepairState {
  revision: number; plan: PluginRepairPlan | null; loading: boolean; applying: boolean;
  confirmed: boolean; error: unknown; outcomeUnknown: boolean;
}
type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
const tokenValid = (token: unknown): token is string => typeof token === 'string' && /^[a-f0-9]{64}$/.test(token);

/** Presentation ownership only. Native approval/CAS and write checks are authoritative. */
export class PluginRepairController {
  private active = false;
  private generation = 0;
  private listeners = new Set<(state: PluginRepairState) => void>();
  private state: PluginRepairState = { revision: 0, plan: null, loading: false, applying: false, confirmed: false, error: null, outcomeUnknown: false };
  constructor(private readonly current: () => boolean, private readonly invoke: Invoke) {}
  snapshot() { return this.state; }
  subscribe(listener: (state: PluginRepairState) => void) { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; }
  mount() { this.active = true; const revision = ++this.generation; this.update({ revision, plan: null, loading: false, applying: false, confirmed: false, error: null, outcomeUnknown: false }); }
  dispose() { this.active = false; ++this.generation; }
  private owns(generation: number) { return this.active && this.generation === generation && this.current(); }
  isCurrent(revision: number) { return this.owns(revision) && this.state.revision === revision; }
  private update(patch: Partial<PluginRepairState>) { this.state = { ...this.state, ...patch }; for (const listener of this.listeners) listener(this.state); }
  async refresh() {
    if (!this.active || !this.current() || this.state.applying) return;
    const generation = ++this.generation;
    this.update({ revision: generation, plan: null, loading: true, applying: false, confirmed: false, error: null, outcomeUnknown: false });
    try {
      const value = await this.invoke('preview_plugin_legacy_repair') as PluginRepairPlan;
      if (!this.owns(generation)) return;
      if (!value || typeof value.canApply !== 'boolean' || (value.canApply && !tokenValid(value.reviewToken))) throw new Error('Invalid repair preview response');
      if (value.reapproval && (!Number.isInteger(value.reapproval.generation) || value.reapproval.generation < 1 || value.reapproval.generation > 32 || !tokenValid(value.reapproval.managementToken) || (value.canApply && value.reviewToken !== value.reapproval.managementToken))) throw new Error('Invalid renewed repair preview response');
      this.update({ plan: value, loading: false });
    } catch (error) { if (this.owns(generation)) this.update({ loading: false, error }); }
  }
  confirm(revision: number, confirmed: boolean) {
    if (!this.owns(revision) || this.state.revision !== revision || !this.state.plan?.canApply || this.state.loading || this.state.applying) return;
    this.update({ confirmed });
  }
  async apply(revision: number): Promise<PluginRepairResult | undefined> {
    const plan = this.state.plan;
    if (!this.owns(revision) || revision !== this.state.revision || !this.state.confirmed || !plan?.canApply || !tokenValid(plan.reviewToken) || this.state.loading || this.state.applying) return;
    this.update({ applying: true, confirmed: false, error: null, outcomeUnknown: false });
    try {
      const value = await this.invoke('apply_plugin_legacy_repair', { reviewToken: plan.reviewToken, confirmKeepCurrent: true }) as PluginRepairResult;
      if (!this.owns(revision)) return;
      if (!value || value.completed !== true || typeof value.repairId !== 'string') throw new Error('Invalid repair completion response');
      this.update({ applying: false, plan: null });
      return value;
    } catch (error) {
      // A host failure may follow publication. Consume this confirmation and
      // require a new read; never automatically repeat the mutating request.
      if (this.owns(revision)) this.update({ applying: false, plan: null, error, outcomeUnknown: true });
    }
  }
}
