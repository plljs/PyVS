const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname, '..');
const ts = require(path.join(root, 'crates/poem-gui/ui/node_modules/typescript'));
function load(name, deps = {}) {
  const module = { exports: {} };
  const source = fs.readFileSync(path.join(root, 'crates/poem-gui/ui/src/utils', name + '.ts'), 'utf8');
  vm.runInNewContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText,
    { module, exports: module.exports, require: key => deps[key] });
  return module.exports;
}
const { collectFileChanges, diffLines, displayFilePath } = load('fileChanges', { './toolValues': load('toolValues') });
const tool = (name, result, extra = {}) => ({ tool_name: name, result: JSON.stringify(result), success: true, status: 'complete', ...extra });
const write = tool('Write', { filePath: 'D:\\repo\\a.txt', originalFile: null, content: 'a\nb\n' });
const edit = tool('Edit', { filePath: 'd:/repo/a.txt', originalFile: 'a\nb\n', oldString: 'b', newString: 'c', replaceAll: false });
assert.equal(displayFilePath('\\\\?\\D:\\repo\\a.txt'), 'D:/repo/a.txt');
assert.equal(displayFilePath('\\\\?\\UNC\\host\\share\\a'), '//host/share/a');
const changes = collectFileChanges([write, edit]);
assert.equal(changes.length, 1);
assert.equal(changes[0].after, 'a\nc\n');
assert.equal(changes[0].created, true);
assert.equal(collectFileChanges([write, tool('Write', { filePath: 'D:/repo/a.txt', originalFile: 'external edit', content: 'next' })]).length, 0);
assert.equal(diffLines('', changes[0].after).filter(l => l.kind === 'add').length, 2);
assert.equal(collectFileChanges([ { ...write, success: false }, { ...write, status: 'running' }, tool('Read', { filePath: 'x', originalFile: '', content: 'x' }) ]).length, 0);
assert.equal(collectFileChanges([tool('Edit', { filePath: 'x', originalFile: 'a', oldString: 'missing', newString: 'b' })]).length, 0);
assert.equal(collectFileChanges([tool('MultiEdit', { filePath: 'x', originalFile: 'aa', edits: [{ oldString: 'a', newString: '$&', replaceAll: true }] })])[0].after, '$&$&');
const replacement = diffLines('a\nb\nc\n', 'a\nx\nc\n');
assert.equal(replacement.filter(l => l.kind === 'add').length, 1);
assert.equal(replacement.filter(l => l.kind === 'remove').length, 1);
const large = diffLines(Array(1000).fill('a').join('\n'), Array(1000).fill('b').join('\n'));
assert.equal(large.length, 2000);
console.log('GUI file review regression passed: checkpoints, net edits, failures, paths, literal replacements, bounded large diffs.');


assert.equal(changes[0].revisions.length, 2);
assert.equal(changes[0].revisions[1].before, 'a\nb\n');
const reverted = collectFileChanges([tool('MultiEdit', { filePath: 'x', originalFile: 'a', edits: [{ oldString: 'a', newString: 'b' }, { oldString: 'b', newString: 'a' }] })]);
assert.equal(reverted.length, 1);
assert.equal(reverted[0].revisions.length, 2);
assert.equal(reverted[0].before, reverted[0].after);
