const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const ts = require('../crates/poem-gui/ui/node_modules/typescript');
const root = path.resolve(__dirname, '../crates/poem-gui/ui/src/components');
const source = fs.readFileSync(path.join(root, 'settings/settingHelpContent.ts'), 'utf8');
const catalog = JSON.parse(source.slice(source.indexOf('= {') + 2).trim().replace(/;$/, ''));
let controls = 0, choices = 0;
for (const file of fs.readdirSync(path.join(root, 'settings')).filter(name => name.endsWith('.tsx') && name !== 'SettingsFieldHelp.tsx').map(name => path.join(root, 'settings', name)).concat(['plugins/McpConnectionsPanel.tsx','common/PluginMarketplaceModal.tsx','common/WorkingDirectoryDialog.tsx'].map(name=>path.join(root,name)))) {
  const content = fs.readFileSync(file, 'utf8');
  const ast = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  function visit(node) {
    if (ts.isJsxSelfClosingElement(node) || ts.isJsxElement(node)) {
      const open = ts.isJsxElement(node) ? node.openingElement : node;
      const tag = open.tagName.getText(ast);
      if (tag === 'SettingsFieldHelp' || tag === 'SettingsHelpIcon') {
        const id = open.attributes.properties.find(attr => attr.name?.getText(ast) === 'helpId')?.initializer?.text;
        assert(catalog[id]?.text.length >= 15, `Missing specific help for ${id}`);
        if (open.attributes.properties.some(attr => attr.name?.getText(ast) === 'choice')) choices++;
      }
      if (['input','select','textarea'].includes(tag) || (tag === 'button' && open.attributes.properties.some(attr => attr.name?.getText(ast) === 'role' && attr.initializer?.text === 'switch'))) {
        // The modal's navigation search is not a persisted setting.
        if (path.basename(file) === 'SettingsModal.tsx' && tag === 'input') return;
        controls++;
        let parent = node.parent, covered = false;
        while (parent) {
          if (ts.isJsxElement(parent) && parent.openingElement.tagName.getText(ast) === 'SettingsFieldHelp') covered = true;
          parent = parent.parent;
        }
        assert(covered, `Uncovered setting control: ${path.basename(file)}:${ast.getLineAndCharacterOfPosition(node.pos).line + 1}`);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(ast);
}
const appearance = { exports: {} };
new Function('exports', ts.transpileModule(fs.readFileSync(path.join(root, '../utils/appearance.ts'),'utf8'), {compilerOptions:{module:ts.ModuleKind.CommonJS}}).outputText)(appearance.exports);
for (const [key] of appearance.exports.numericAppearanceFields) assert(catalog[`appearance.numeric.${key}`], `Missing detailed appearance help: ${key}`);
for (const key of ['uiFont','chatFont','sessionFont','codeFont']) assert(catalog[`appearance.font.${key}`]);
for (const key of ['top_k','capacity','retention','retrieval_interval']) assert(catalog[`memory.scheduler.${key}`]);
for (const key of ['image_input','audio_input','vision','audio']) assert(catalog[`api.media.${key}`]);
console.log(`PASS ${controls} form/switch declarations covered, ${choices} choice declarations, ${Object.keys(catalog).length} help entries, dynamic numeric/font/memory/media help coverage`);

