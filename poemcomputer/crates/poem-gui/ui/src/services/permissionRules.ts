import type { PermissionRule } from '../stores/useConfigStore';

/** Preserve rules that were not explicitly edited, including wildcard and offline tools. */
export function mergePermissionToolRules(
  original: PermissionRule[],
  tools: { name: string; behavior: string; default_behavior: string }[],
  editedNames: ReadonlySet<string>,
  resetNames: ReadonlySet<string> = new Set(),
): PermissionRule[] {
  const names = new Set([...editedNames].map(name => name.toLowerCase()));
  const rules = original.filter(rule => !rule.command_pattern?.trim() && !names.has(rule.tool_name.toLowerCase()));
  for (const tool of tools) {
    if (!names.has(tool.name.toLowerCase())) continue;
    if (resetNames.has(tool.name)) continue;
    rules.push({ id: tool.name, tool_name: tool.name, behavior: tool.behavior === 'hard_deny' ? 'deny' : tool.behavior, hard_deny: tool.behavior === 'hard_deny' });
  }
  return rules;
}
