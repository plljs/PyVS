const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const root = path.resolve(__dirname, '..');
const source = fs.readFileSync(path.join(root, 'crates/poem-gui/src/commands/core.rs'), 'utf8').replace(/\r\n/g, '\n');
function extract(name) {
 const start = source.indexOf(`fn ${name}(`); assert(start >= 0);
 let cursor = source.indexOf('{', start), depth = 1;
 for (let index = cursor + 1; index < source.length; index++) {
  if (source[index] === '{') depth++;
  if (source[index] === '}' && --depth === 0) return source.slice(start, index + 1);
 }
 throw new Error('Unclosed production function');
}
const testSource = `use std::collections::{BTreeMap, BTreeSet};
${extract('normalize_gui_tool_history')}
${extract('has_provider_visible_content')}
fn binding() -> poem_protocol::SkillContextBinding {
 poem_protocol::SkillContextBinding { schema_version: 1, name: "fixture".into(), catalog_revision: "catalog".into(), expanded_content_revision: Some("instructions".into()) }
}
#[test] fn ordinary_history_retains_authority_metadata() {
 use poem_protocol::{Message, MessageRole};
 for role in [MessageRole::User, MessageRole::Assistant] {
  let mut message = Message::text(role, "fixture"); message.is_meta = true; message.skill_context = vec![binding()];
  assert_eq!(normalize_gui_tool_history(vec![message.clone()]), vec![message]);
 }
}
#[test] fn split_tool_turn_retains_metadata_without_granting_it_to_tool_output() {
 use poem_protocol::{Message, MessageRole, ContentBlock, ToolUseId};
 let id = ToolUseId::new("fixture-call").unwrap();
 let mut message = Message::new(MessageRole::Assistant, vec![
  ContentBlock::ToolUse { id: id.clone(), name: "Read".into(), input_json: "{}".into() },
  ContentBlock::ToolResult { tool_use_id: id, content: "fixture output".into(), is_error: false },
  ContentBlock::Text { text: "fixture answer".into() },
 ]); message.is_meta = true; message.skill_context = vec![binding()];
 let history = normalize_gui_tool_history(vec![message]); assert_eq!(history.len(), 3);
 for index in [0, 2] { assert!(history[index].is_meta); assert_eq!(history[index].skill_context, vec![binding()]); }
 assert!(!history[1].is_meta); assert!(history[1].skill_context.is_empty());
 assert!(poem_protocol::validate_tool_pairing(&history).is_ok());
}
`;
const deps = path.join(root, 'target/debug/deps');
const libraries = fs.readdirSync(deps).filter(name => /^libpoem_protocol-.*\.rlib$/.test(name)).map(name => path.join(deps, name)).sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
assert(libraries.length, 'Build poem-protocol in the dev profile before running this regression');
const output = path.join(root, 'target/gui-compile-repair-regression'); fs.mkdirSync(output, {recursive: true});
const input = path.join(output, 'history_metadata.rs'), binary = path.join(output, process.platform === 'win32' ? 'history_metadata.exe' : 'history_metadata'); fs.writeFileSync(input, testSource);
for (const [command,args] of [['rustc',['--edition=2024','--test',input,'--extern',`poem_protocol=${libraries[0]}`,'-L',`dependency=${deps}`,'-o',binary]],[binary,[]]]) {
 const result=spawnSync(command,args,{cwd:root,encoding:'utf8'}); process.stdout.write(result.stdout||''); process.stderr.write(result.stderr||'');
 if(result.error) throw result.error; if(result.status !== 0) process.exit(result.status || 1);
}
console.log('PASS: production GUI history normalization preserves skill context and metadata; generated tool output has no inherited authority.');
