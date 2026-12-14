import type { MemosLocalServicesSettings } from '../stores/useConfigStore';

export const defaultMemosLocalServices: MemosLocalServicesSettings = {
  erlang:false, java:false, neo4j:false, postgres:false, qdrant:false, rabbitmq:false, redis:false,
};

export function toggleMemosDependency(current: MemosLocalServicesSettings, name: keyof MemosLocalServicesSettings, enabled: boolean): MemosLocalServicesSettings {
  const next = { ...current, [name]: enabled };
  if (name === 'neo4j' && enabled) next.java = true;
  if (name === 'rabbitmq' && enabled) next.erlang = true;
  if (name === 'java' && !enabled) next.neo4j = false;
  if (name === 'erlang' && !enabled) next.rabbitmq = false;
  return next;
}
