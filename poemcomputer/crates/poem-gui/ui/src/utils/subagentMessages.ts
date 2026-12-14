import { translateCurrent } from "../i18n";
import type { Message, ToolResult } from '../stores/useMessageStore';
import { explicitToolName } from './toolPresentation';
import { isQueryCancellation } from './errors';

type RecordValue = Record<string, unknown>;
export interface AgentProtocolMessage { role: string; content: RecordValue[]; is_meta?: boolean }
const record = (value: unknown): RecordValue => value && typeof value === 'object' ? value as RecordValue : {};
const text = (value: unknown) => typeof value === 'string' ? value : '';
const inputValue = (value: unknown) => { if (typeof value !== 'string') return value; try { return JSON.parse(value); } catch { return value; } };

/** One projection for durable replay and live events, pairing tools across messages. */
export function subagentMessages(agentId: string, events: RecordValue[], legacy: AgentProtocolMessage[] = []): Message[] {
  const messages: Message[] = [];
  let round = 'legacy', counter = 0, timestamp = 0, roundStartedAt: number | undefined;
  const add = (role: string, content = '') => {
    const message: Message = { id: `${agentId}:${round}:${counter++}`, role, content, timestamp, processStartedAt: role === 'assistant' ? roundStartedAt : undefined, status: role === 'assistant' ? 'streaming' : 'complete', thinking: '', tool_uses: [], process_items: [] };
    messages.push(message); return message;
  };
  // 一个 round（一次智能体运行）在界面上只对应一条助手消息：模型每走一步产生的文字和工具都归并进去，
  // 与主对话一致。此前用「status === streaming」判断是否复用，而每条协议消息处理完都会被标成
  // complete，于是每个模型步骤都变成一条独立消息（真实会话里 94 步 = 94 条，其中 90 条正文为空）。
  const assistant = () => {
    const last = messages[messages.length - 1];
    return last?.role === 'assistant' && last.id.startsWith(`${agentId}:${round}:`) ? last : add('assistant');
  };
  // 工具调用之前的文字是过程说明而不是最终回答：移入过程（思考）区，正文只留最终回答。
  const moveTextToProcess = (message: Message) => {
    const value = message.content;
    if (!value.trim()) return;
    message.thinking = `${message.thinking?.trim() ? `${message.thinking}\n\n` : ''}${value}`;
    const last = message.process_items![message.process_items!.length - 1];
    if (last?.type === 'text') last.text += `\n\n${value}`; else message.process_items!.push({ type: 'text', text: value });
    message.content = '';
  };
  const completeStreaming = (prefix = '') => {
    for (const item of messages) if (item.role === 'assistant' && item.status === 'streaming' && item.id.startsWith(prefix)) item.status = 'complete';
  };
  const findTool = (id: string) => {
    for (let i = messages.length - 1; i >= 0; i--) {
      const tool = (messages[i].id.startsWith(`${agentId}:${round}:`) ? messages[i].tool_uses : undefined)?.find(tool => tool.tool_use_id === id);
      if (tool) return tool;
    }
  };
  const call = (value: RecordValue) => {
    const id = text(value.id);
    const existing = id ? findTool(id) : undefined;
    if (existing) {
      existing.tool_name = explicitToolName(text(value.name), inputValue(value.input ?? value.input_json), existing.result)
        || explicitToolName(existing.tool_name, existing.input, existing.result) || existing.tool_name;
      const actualInput = inputValue(value.input ?? value.input_json);
      if (actualInput !== undefined) existing.input = actualInput;
      if (existing.status === 'permission_requested' || existing.status === 'permission_resolved') existing.status = 'running';
      return;
    }
    const message = assistant();
    moveTextToProcess(message);
    const tool: ToolResult = { tool_use_id: id || `${message.id}:tool:${message.tool_uses!.length}`, tool_name: explicitToolName(text(value.name), inputValue(value.input ?? value.input_json), undefined) || 'unknown', input: inputValue(value.input ?? value.input_json), result: '', success: true, status: 'running', progress: [] };
    message.tool_uses!.push(tool); message.process_items!.push({ type: 'tool', tool });
  };
  const result = (id: string, content: unknown, error: boolean) => {
    let tool = findTool(id);
    if (!tool) { call({ id, name: 'unknown' }); tool = findTool(id); }
    if (tool) { tool.result = content; tool.tool_name = explicitToolName(tool.tool_name, tool.input, content) || tool.tool_name; tool.success = !error; tool.status = error ? 'error' : 'complete'; tool.error = error ? (text(content) || JSON.stringify(content)) : undefined; }
  };
  const thinking = (value: string) => {
    if (!value) return;
    const message = assistant(); message.thinking = `${message.thinking || ''}${value}`;
    const last = message.process_items![message.process_items!.length - 1];
    if (last?.type === 'text') last.text += value; else message.process_items!.push({ type: 'text', text: value });
  };
  const protocol = (source: AgentProtocolMessage) => {
    if (source.is_meta || source.role === 'system') return;
    const blocks = Array.isArray(source.content) ? source.content : [];
    const visibleText = blocks.filter(block => block.type === 'text').map(block => text(block.text)).join('');
    const mediaBlocks=blocks.filter(block=>block.type==='image'||block.type==='audio');
    if (source.role === 'user') {
      if (visibleText || mediaBlocks.length) {const message=add('user', visibleText);message.content_blocks=mediaBlocks;}
      for (const block of blocks) if (block.type === 'tool_result') result(text(block.tool_use_id), block.content, block.is_error === true);
      return;
    }
    const message = assistant();
    if (visibleText || !message.content.trim()) message.content = visibleText;
    message.content_blocks=mediaBlocks;
    const completeThinking = blocks.filter(block => block.type === 'thinking').map(block => text(block.thinking)).join('');
    if (!message.thinking && completeThinking) thinking(completeThinking);
    for (const block of blocks) {
      if (block.type === 'tool_use') call(block);
      else if (block.type === 'tool_result') result(text(block.tool_use_id), block.content, block.is_error === true);
    }
  };
  if (!events.length) { legacy.forEach(protocol); completeStreaming(); return messages; }
  // Older logs may interleave rounds; group by durable round identity, not the
  // last round_started encountered in the global append stream.
  const rounds = new Map<string, RecordValue[]>();
  let eventRound = 'legacy';
  for (const [index, event] of events.entries()) {
    eventRound = text(event.roundId) || (event.type === 'round_started' ? `legacy-round-${event.sequence ?? index}` : eventRound);
    const list = rounds.get(eventRound) || []; list.push(event); rounds.set(eventRound, list);
  }
  const seen = new Set<string>();
  for (const [roundKey, entries] of rounds) for (const event of entries) {
    round = roundKey;
    if (typeof event.sequence === 'number') { const identity = `${roundKey}:${event.sequence}`; if (seen.has(identity)) continue; seen.add(identity); }
    timestamp = typeof event.timestamp === 'number' ? event.timestamp : timestamp;
    const type = text(event.type), id = text(event.toolUseId);
    if (type === 'base_history' && Array.isArray(event.messages)) { event.messages.forEach(message => protocol(record(message) as unknown as AgentProtocolMessage)); completeStreaming(); }
    else if (type === 'round_started') { round = roundKey; roundStartedAt = timestamp > 0 ? timestamp : undefined; add('user', text(event.prompt)); }
    else if (type === 'content_delta') assistant().content += text(event.delta);
    else if (type === 'thinking_delta') thinking(text(event.thinking));
    else if (type === 'message') protocol(record(event.message) as unknown as AgentProtocolMessage);
    else if (type === 'tool_call') call(record(event.toolCall));
    else if (type === 'tool_result' || type === 'tool_failed') result(id, event.content ?? event.error ?? '', type === 'tool_failed' || event.isError === true);
    else if (type === 'tool_progress') { const tool = findTool(id); if (tool) tool.progress = [...(tool.progress || []), text(event.message)]; }
    else if (type === 'permission_requested' || type === 'permission_resolved') {
      if (!findTool(id) && type === 'permission_requested') call({ id, name: event.toolName, input: event.input });
      const tool = findTool(id); if (tool && tool.status !== 'complete' && tool.status !== 'error') tool.status = type;
    }
    else if (type === 'cancelled' || type === 'round_cancelled' || ((type === 'error' || type === 'round_failed') && isQueryCancellation(event))) {
      const last = messages[messages.length - 1];
      const message = last?.role === 'assistant' ? last : assistant();
      message.status = 'cancelled';
      message.processFinishedAt = timestamp;
      if (!message.content && !message.thinking && !message.tool_uses?.length) message.content = translateCurrent('stream.queryCancelled');
      for (const tool of message.tool_uses || []) if (tool.status !== 'complete' && tool.status !== 'error') { tool.status = 'cancelled'; }
    }
    else if (type === 'error' || type === 'round_failed') {
      const last = messages[messages.length - 1];
      const message = last?.role === 'assistant' ? last : assistant();
      message.process_items!.push({ type: 'error', text: text(event.message) || translateCurrent("ui.text.a00b33088dbc") });
      if (type === 'round_failed') { message.processFinishedAt = timestamp; message.status = 'error'; for (const tool of message.tool_uses || []) if (tool.status !== 'complete' && tool.status !== 'error') { tool.status = 'error'; tool.success = false; tool.error = translateCurrent("ui.text.3cd1e27e45c8"); } }
    } else if (type === 'round_finished') { for (const item of messages) if (item.id.startsWith(`${agentId}:${round}:`) && item.processStartedAt) item.processFinishedAt = timestamp; completeStreaming(`${agentId}:${round}:`); }
  }
  return messages;
}
