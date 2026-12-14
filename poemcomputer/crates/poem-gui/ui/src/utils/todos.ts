export type TodoStatus = 'pending' | 'in_progress' | 'completed';

export interface TodoDisplayItem {
  content: string;
  status: TodoStatus;
  activeForm?: string;
}

export interface TodoToolValue {
  input?: unknown;
  result?: unknown;
  status?: 'running' | 'complete' | 'error' | 'cancelled' | 'permission_requested' | 'permission_resolved';
}

export function normalizeTodoStatus(value: unknown): TodoStatus {
  if (typeof value !== 'string') return 'pending';
  const normalized = value.trim().toLowerCase();
  if (normalized === 'in_progress' || normalized === 'completed') return normalized;
  return 'pending';
}

export function todoItemsFromInput(value: unknown): TodoDisplayItem[] | null {
  const record = asRecord(parseMaybeJson(value));
  return record ? parseTodoProperty(record, 'todos') : null;
}

export function todoItemsFromResult(value: unknown): TodoDisplayItem[] | null {
  const record = asRecord(parseMaybeJson(value));
  if (!record) return null;

  const current = parseTodoProperty(record, 'newTodos');
  if (current !== null) return current;

  // 旧版运行时将更新后的列表作为 `todos` 返回。`oldTodos` 是
  // 之前的快照，绝不能作为当前检查清单渲染。
  return parseTodoProperty(record, 'todos');
}

export function todoItemsFromToolUse(tool: TodoToolValue): TodoDisplayItem[] | null {
  if (tool.status === 'error') {
    return todoItemsFromResult(tool.result);
  }
  const isPending = tool.status === 'running'
    || tool.status === 'permission_requested'
    || tool.status === 'permission_resolved';

  if (isPending) {
    return todoItemsFromInput(tool.input) ?? todoItemsFromResult(tool.result);
  }
  return todoItemsFromResult(tool.result) ?? todoItemsFromInput(tool.input);
}

export function todoItemsFromUnknown(value: unknown): TodoDisplayItem[] | null {
  return todoItemsFromResult(value) ?? todoItemsFromInput(value);
}

function parseTodoProperty(record: Record<string, unknown>, property: string): TodoDisplayItem[] | null {
  const value = record[property];
  if (!Array.isArray(value)) return null;
  return value.flatMap((item) => {
    const todo = asRecord(item);
    if (!todo) return [];
    const content = firstNonEmptyString(todo.content, todo.activeForm);
    if (!content) return [];
    const legacyCompleted = todo.status === undefined && todo.completed === true;
    const activeForm = firstNonEmptyString(todo.activeForm);
    return [{
      content,
      status: legacyCompleted ? 'completed' : normalizeTodoStatus(todo.status),
      ...(activeForm ? { activeForm } : {}),
    }];
  });
}

function parseMaybeJson(value: unknown): unknown {
  if (typeof value !== 'string') return value;
  const trimmed = value.trim().replace(/^(?:JSON|json)\s*\r?\n\s*/, '').trim();
  if (!trimmed.startsWith('{')) return value;
  try {
    return JSON.parse(trimmed);
  } catch {
    return value;
  }
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

function firstNonEmptyString(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return undefined;
}
