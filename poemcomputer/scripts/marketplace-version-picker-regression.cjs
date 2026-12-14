const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ui = path.resolve(__dirname, '../crates/poem-gui/ui');
const ts = require(path.join(ui, 'node_modules/typescript'));
const source = fs.readFileSync(path.join(ui, 'src/components/common/MarketplaceVersionPicker.tsx'), 'utf8');
const code = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2020 } }).outputText;
for (const [current, target, downgrade] of [
  ['1.0.0', '2.0.0', false], ['2.0.0', '1.0.0', true],
  ['1.0.0', '1.0.0-beta.1', true], ['1.0.0-beta.1', '1.0.0', false],
  ['1.0.0-beta.2', '1.0.0-beta.11', false], ['1.0.0-beta', '1.0.0-2', true],
  ['1.0.0-alpha.1', '1.0.0-alpha', true], ['1.0.0+one', '1.0.0+two', false],
  ['1', '1.0.1', false], ['1.1', '1', true], ['1.0.1', '1.0', true],
  ['9007199254740993.0.0', '9007199254740992.0.0', true],
]) {
  for (const confirmed of [false, true]) {
    const states = [target, confirmed], exports = {}, downloads = [];
    const jsx = (type, props) => ({type, props});
    vm.runInNewContext(code, { exports, require: name => {
      if (name === 'react') return {useState: () => [states.shift(), () => {}]};
      if (name === 'react/jsx-runtime') return {jsx, jsxs: jsx};
      if (name === '../../i18n') return {useI18n: () => ({t: key => key})};
      throw new Error(name);
    }});
    const tree = exports.MarketplaceVersionPicker({item:{name:'fixture', installed:true, installed_version:current}, versions:[{id:'release',version:target,prerelease:target.includes('-')}], disabled:false, onDownload:(...args)=>downloads.push(args)});
    const children = tree.props.children;
    const button = children.find(child => child?.type === 'button');
    assert.equal(button.props.disabled, downgrade && !confirmed, `${current} -> ${target}`);
    assert.equal(children.some(child => child?.type === 'label'), downgrade);
    if (!button.props.disabled) {
      button.props.onClick();
      assert.equal(downloads[0][2], downgrade && confirmed);
    }
  }
}
console.log('PASS: actual version picker distinguishes upgrades, downgrades, prereleases and build metadata.');
