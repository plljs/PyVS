import { toolValueRecords } from './toolValues';
import type { ChildAgentStatus } from '../components/sidebar/SubagentTree';

/** Resolve identity from durable tool results before falling back to the launch name. */
export function subagentSelection(parentSessionId: string | undefined, input: unknown, result: unknown, status: string, error?: string): { parentSessionId: string; agent: ChildAgentStatus } | undefined {
  if (!parentSessionId) return;
  const results = toolValueRecords(result, 8);
  const inputs = toolValueRecords(input, 8);
  const text = (records: Record<string, unknown>[], keys: string[]) => {
    for (const record of records) for (const key of keys) {
      const value = record[key];
      if (typeof value === 'string' && value.trim()) return value.trim();
    }
  };
  const id = text(results, ['agentId', 'agent_id']) || text(inputs, ['agentId', 'agent_id', 'name']);
  if (!id) return;
  const persistedStatus = text(results, ['status']);
  const resolvedStatus = status === 'cancelled' ? 'cancelled' : status === 'error' ? 'failed'
    : ['completed', 'failed', 'stopped', 'waiting', 'waiting_for_message'].includes(persistedStatus || '') ? persistedStatus!
    : status === 'running' || persistedStatus === 'async_launched' ? 'running' : 'completed';
  return { parentSessionId, agent: {
    id, name: text(inputs, ['name', 'description']) || text(results, ['description']) || id,
    status: resolvedStatus, session_id: parentSessionId,
    current_task: text(inputs, ['prompt']) || text(results, ['prompt']) || null,
    output: text(results, ['output']) || null, error: error || null,
  } };
}
