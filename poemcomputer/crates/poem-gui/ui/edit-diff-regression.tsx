import { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { CollapsibleToolResult } from './src/components/conversation/CollapsibleContent';
import { editPreview, previewContext } from './src/utils/editPreview';
import { useConfigStore } from './src/stores/useConfigStore';
import { initializeI18n } from './src/i18n';
import chinese from './src/locales/zh-CN.json';
import english from './src/locales/en-US.json';
import './src/index.css';

const assertions: string[] = [];
function check(label: string, condition: unknown) { if (!condition) throw new Error(label); assertions.push(label); }
const path = 'C:\\Users\\plone\\poemai\\work\\agent_runtime.rs';
const prefix = '// prior code\n'.repeat(5269);
const code = `#[test]
fn agent_model_selection_is_scoped_persistent_and_used_by_followup() {
    let root = tempfile::tempdir().unwrap();
    let mut parent = crate::CliContext::snapshot().with_workspace(root.path());
    parent.runtime_config.project.api.model = Some("parent-model".into());
    let session = poem_protocol::SessionId::new("model-selection");
    let tasks_root = root.path().join("sessions/model-selection/tasks");
    let handles = parent.session_agent_state.handles_for_session(&session);
    let mut request = request_with_agent_definition(agent_definition());
    request.name = "model-child".into();
${'    let value = "long content for scroll";\n'.repeat(38)}}`;
const insertion = { filePath: path, originalFile: prefix + '#[test]\n', oldString: '#[test]\n', newString: code };
const insertPreview = editPreview('Edit', {}, insertion)!;
check('完整检查点行号及增删计数', insertPreview.added === 48 && insertPreview.removed === 0 && previewContext(insertPreview.blocks[0].lines).some(line => line.kind === 'add' && line.newLine === 5271));
check('上下文按变更范围截取', previewContext(insertPreview.blocks[0].lines).length < 55);
const replacement = { filePath: path, originalFile: 'alpha\nbeta\ngamma\n', oldString: 'beta', newString: 'BETTER\nSECOND' };
const replacePreview = editPreview('Edit', {}, replacement)!;
check('替换保留删除和新增行号', replacePreview.added === 2 && replacePreview.removed === 1 && replacePreview.blocks[0].lines.find(line => line.kind === 'remove')?.oldLine === 2);
const deletion = { ...replacement, newString: '' };
const deletePreview = editPreview('Edit', {}, deletion)!;
check('空字符串删除不被当作缺失字段', deletePreview.removed === 1 && deletePreview.blocks[0].lines.some(line => line.kind === 'remove' && line.text === 'beta'));
const multi = { filePath: path, originalFile: 'old old\n', edits: [
  { oldString: 'old', newString: 'mid', replaceAll: true }, { oldString: 'mid mid', newString: 'final' },
] };
const multiPreview = editPreview('MultiEdit', {}, multi)!;
check('多次编辑展示最终合并差异', multiPreview.blocks[0].after === 'final\n' && multiPreview.added === 1 && multiPreview.removed === 1);
const hunks = { filePath: path, structuredPatch: [
  { oldStart: 5269, newStart: 5269, lines: [' #[test]', '-fn old_name() {}', '+fn new_name() {}', '\\ No newline at end of file'] },
  { oldStart: 9000, newStart: 9000, lines: ['-let old = 1;', '+let next = 2;'] },
] };
const patchPreview = editPreview('Edit', {}, { content: [{ type: 'text', text: JSON.stringify(hunks) }] })!;
check('历史传输包装及不连续 hunk', patchPreview.blocks.length === 2 && patchPreview.added === 2 && patchPreview.removed === 2 && patchPreview.blocks[1].lines[1].newLine === 9000 && patchPreview.blocks[1].lines[1].newSourceLine === 1);
const largeOriginal = '// very long preceding source line\n'.repeat(8999) + 'let old = 1;';
const large = { filePath: path, originalFile: largeOriginal, oldString: 'let old = 1;', newString: 'let next = 2;', structuredPatch: [hunks.structuredPatch[1]] };
const largePreview = editPreview('Edit', {}, large)!;
check('大文件尾部编辑使用局部语法高亮源', largePreview.blocks[0].after === 'let next = 2;' && largePreview.blocks[0].lines[1].newLine === 9000 && largePreview.blocks[0].lines[1].newSourceLine === 1);
const excerpt = editPreview('Edit', { file_path: path }, JSON.stringify({ old_string: '', new_string: 'fn new_file() {}' }))!;
check('旧记录字段别名及未知行号', excerpt.added === 1 && excerpt.removed === 0 && excerpt.blocks[0].lines[0].newLine === null);
check('缺少数据保留通用结果', editPreview('Edit', {}, 'Success') === null && editPreview('Read', {}, insertion) === null);

(window as any).__TAURI_INTERNALS__ = { invoke: async (command: string, args: any) => {
  if (command === 'gui_load_locale') return args.locale === 'en-US' ? english : chinese;
  if (command === 'write_clipboard_text') { (window as any).copiedDiff = args.text; return; }
  return [];
} };
useConfigStore.setState({ config: { language: 'zh-CN' } as any });
await initializeI18n('zh-CN');
const samples = { insertion, replacement, deletion, multi, hunks, large, excerpt: { filePath: path, oldString: '', newString: 'fn added() {}' }, failure: 'permission denied', malformed: { note: 'result without edit data' } };
function Harness() {
  const [sample, setSample] = useState<keyof typeof samples>('insertion');
  const [status, setStatus] = useState<'complete' | 'running' | 'error'>('complete');
  const [signal, setSignal] = useState(0);
  (window as any).editTest = { assertions, sample: (key: keyof typeof samples, nextStatus = 'complete') => { setSample(key); setStatus(nextStatus as typeof status); },
    expand: () => setSignal(value => value + 1), light: () => { document.documentElement.classList.remove('dark'); document.documentElement.dataset.theme = 'light'; },
    dark: () => { document.documentElement.classList.add('dark'); document.documentElement.dataset.theme = 'dark'; } };
  return <main style={{ width: '100%', maxWidth: 860, margin: '24px auto', padding: 20 }} className="message-item">
    <CollapsibleToolResult key={sample + status} toolName={sample === 'multi' ? 'MultiEdit' : 'Edit'} result={samples[sample]}
      input={{ file_path: path, old_string: 'old content', new_string: 'new content' }} status={status}
      isError={status === 'error'} error={status === 'error' ? 'permission denied' : undefined} expandSignal={signal || undefined} />
  </main>;
}
createRoot(document.getElementById('root')!).render(<Harness />);
