"""第二批：错误/状态文案迁移。精确匹配，次数不符中止；兼容 CRLF；写 fragments/L2.json。"""
import json, sys
SRC = 'D:/poem/poemcomputer/crates/poem-cli/src/'
LF = chr(10); CRLF = chr(13) + chr(10)

# (文件, 旧代码, 新代码, 键, en, zh)   旧/新代码用 LF 书写，遇 CRLF 文件自动转换
E = []
def add(f, old, new, key, en, zh=None, **kw):
    E.append((f, old, new, 'cli.' + key, en, zh))

# config_assist.rs
for old_lit, key, zh in [
 ('Missing action', 'configAssist.missingAction', '缺少 action'),
 ('Missing key', 'configAssist.missingKey', '缺少 key'),
 ('Invalid or missing settings source', 'configAssist.invalidSource', '设置来源无效或缺失'),
 ('Settings context unavailable', 'configAssist.contextUnavailable', '设置上下文不可用'),
 ('set requires value', 'configAssist.setNeedsValue', 'set 需要提供 value'),
 ('Invalid settings action', 'configAssist.invalidAction', '设置操作无效'),
 ('Settings commit observation unavailable after commit', 'configAssist.commitObservationUnavailable', '提交后无法观察到设置变更'),
]:
    add('config_assist.rs', 'error("%s".into())' % old_lit, 'error(t("cli.%s"))' % key, key, old_lit, zh)
add('config_assist.rs', 'reason: "Native configuration assistance/write scope is unavailable".into(),',
    'reason: t("cli.configAssist.writeScopeUnavailable"),', 'configAssist.writeScopeUnavailable',
    'Native configuration assistance/write scope is unavailable', '原生配置辅助/写入范围不可用')
add('config_assist.rs', 'return Err("Native configuration schema unavailable".into());',
    'return Err(t("cli.configAssist.schemaUnavailable"));', 'configAssist.schemaUnavailable',
    'Native configuration schema unavailable', '原生配置 schema 不可用')
add('config_assist.rs', '.ok_or_else(|| format!("Unknown published settings-schema key: {key}"))?;',
    '.ok_or_else(|| t_with_params("cli.configAssist.unknownSchemaKey", &[("key", key)]))?;',
    'configAssist.unknownSchemaKey', 'Unknown published settings-schema key: {key}', '未知的已发布设置 schema 键：{key}')
add('config_assist.rs', 'reason: "Unexpected native validation result".into(),',
    'reason: t("cli.configAssist.unexpectedValidation"),', 'configAssist.unexpectedValidation',
    'Unexpected native validation result', '原生校验返回了意外结果')
# plan.rs
add('plan.rs', 'reason: format!("cannot create plan directory: {error}"),',
    'reason: t_with_params("cli.plan.createDirFailed", &[("error", &error.to_string())]),',
    'plan.createDirFailed', 'cannot create plan directory: {error}', '无法创建计划目录：{error}')
add('plan.rs', 'reason: format!("cannot create plan file: {error}"),',
    'reason: t_with_params("cli.plan.createFileFailed", &[("error", &error.to_string())]),',
    'plan.createFileFailed', 'cannot create plan file: {error}', '无法创建计划文件：{error}')
add('plan.rs', '"Opened plan in editor".to_string(),', 't("cli.plan.openedInEditor"),',
    'plan.openedInEditor', 'Opened plan in editor', '已在编辑器中打开计划')
# workspace_trust.rs
add('workspace_trust.rs', 'reason: format!("cannot persist workspace trust: {error}"),',
    'reason: t_with_params("cli.workspaceTrust.persistFailed", &[("error", &error.to_string())]),',
    'workspaceTrust.persistFailed', 'cannot persist workspace trust: {error}', '无法保存工作区信任状态：{error}')
add('workspace_trust.rs', 'reason: format!("cannot resolve workspace path: {error}"),',
    'reason: t_with_params("cli.workspaceTrust.resolvePathFailed", &[("error", &error.to_string())]),',
    'workspaceTrust.resolvePathFailed', 'cannot resolve workspace path: {error}', '无法解析工作区路径：{error}')
# keybindings.rs
add('keybindings.rs', '''reason: format!(
                "failed to create keybindings directory {}: {error}",
                parent.display()
            ),''', '''reason: t_with_params(
                "cli.keybindings.createDirFailed",
                &[
                    ("path", &parent.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),''', 'keybindings.createDirFailed', 'failed to create keybindings directory {path}: {error}', '无法创建快捷键目录 {path}：{error}')
add('keybindings.rs', '''reason: format!(
                        "failed to write keybindings template {}: {error}",
                        path.display()
                    ),''', '''reason: t_with_params(
                        "cli.keybindings.writeTemplateFailed",
                        &[
                            ("path", &path.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),''', 'keybindings.writeTemplateFailed', 'failed to write keybindings template {path}: {error}', '无法写入快捷键模板 {path}：{error}')
add('keybindings.rs', '''reason: format!(
                    "failed to create keybindings template {}: {error}",
                    path.display()
                ),''', '''reason: t_with_params(
                    "cli.keybindings.createTemplateFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),''', 'keybindings.createTemplateFailed', 'failed to create keybindings template {path}: {error}', '无法创建快捷键模板 {path}：{error}')
# agents / files / remote_env
add('agents.rs', '"No agents found.".to_string()', 't("cli.agents.none")', 'agents.none', 'No agents found.', '没有找到智能体。')
add('files.rs', 'return Ok("No files in context.".to_string());', 'return Ok(t("cli.files.none"));', 'files.none', 'No files in context.', '上下文中没有文件。')
add('remote_env.rs', 'reason: "Error: Selected environment not found".to_string(),', 'reason: t("cli.remoteEnv.selectedNotFound"),',
    'remoteEnv.selectedNotFound', 'Error: Selected environment not found', '错误：未找到所选环境')
# permission_updates / model_agent_hook
add('permission_updates.rs', '.map_err(|error| format!("invalid permission updates JSON: {error}"))?;',
    '.map_err(|error| t_with_params("cli.permissionUpdates.invalidJson", &[("error", &error.to_string())]))?;',
    'permissionUpdates.invalidJson', 'invalid permission updates JSON: {error}', '权限更新 JSON 无效：{error}')
add('permission_updates.rs', '.ok_or_else(|| "permission updates must be an array".to_string())?;',
    '.ok_or_else(|| t("cli.permissionUpdates.mustBeArray"))?;', 'permissionUpdates.mustBeArray',
    'permission updates must be an array', '权限更新必须是数组')
add('model_agent_hook.rs', 'reason: format!("Invalid Agent hook verdict: {error}"),',
    'reason: t_with_params("cli.agentHook.invalidVerdict", &[("error", &error.to_string())]),',
    'agentHook.invalidVerdict', 'Invalid Agent hook verdict: {error}', 'Agent 钩子的判定无效：{error}')
add('model_agent_hook.rs', 'reason: "Agent hook verdict requires a nonempty reason".into(),',
    'reason: t("cli.agentHook.verdictNeedsReason"),', 'agentHook.verdictNeedsReason',
    'Agent hook verdict requires a nonempty reason', 'Agent 钩子的判定必须带有非空理由')
add('model_agent_hook.rs', 'reason: "Agent hook verdict store unavailable".into(),',
    'reason: t("cli.agentHook.verdictStoreUnavailable"),', 'agentHook.verdictStoreUnavailable',
    'Agent hook verdict store unavailable', 'Agent 钩子判定存储不可用')
# tui_app.rs 权限选项标签（测试依赖英文原文，en 保持原文）
add('tui_app.rs', 'return "Yes, and allow Poem to edit its own settings for this session".to_string();',
    'return t("cli.tui.permLabel.editOwnSettingsSession");', 'tui.permLabel.editOwnSettingsSession',
    'Yes, and allow Poem to edit its own settings for this session', '是，并允许 Poem 在本会话中修改自己的设置')
add('tui_app.rs', '.map(|dir| format!("Yes, allow all edits in {dir}/ during this session"))',
    '.map(|dir| t_with_params("cli.tui.permLabel.allowEditsInDirSession", &[("dir", &dir)]))',
    'tui.permLabel.allowEditsInDirSession', 'Yes, allow all edits in {dir}/ during this session', '是，本会话中允许对 {dir}/ 下的所有编辑')
add('tui_app.rs', '.unwrap_or_else(|| "Yes, allow all edits during this session".to_string())',
    '.unwrap_or_else(|| t("cli.tui.permLabel.allowEditsSession"))', 'tui.permLabel.allowEditsSession',
    'Yes, allow all edits during this session', '是，本会话中允许所有编辑')
add('tui_app.rs', 'return "Yes, during this session".to_string();', 'return t("cli.tui.permLabel.yesSession");',
    'tui.permLabel.yesSession', 'Yes, during this session', '是，本会话中允许')
add('tui_app.rs', '.map(|dir| format!("Yes, allow reading from {dir}/ during this session"))',
    '.map(|dir| t_with_params("cli.tui.permLabel.allowReadDirSession", &[("dir", &dir)]))',
    'tui.permLabel.allowReadDirSession', 'Yes, allow reading from {dir}/ during this session', '是，本会话中允许读取 {dir}/ 下的内容')
add('tui_app.rs', '.unwrap_or_else(|| "Yes, during this session".to_string())', '.unwrap_or_else(|| t("cli.tui.permLabel.yesSession"))',
    'tui.permLabel.yesSession', 'Yes, during this session', '是，本会话中允许')

IMPORTS = {  # 需要补的 use
    'files.rs': 'use poem_i18n::t;', 'remote_env.rs': 'use poem_i18n::t;',
    'workspace_trust.rs': 'use poem_i18n::t_with_params;', 'keybindings.rs': 'use poem_i18n::t_with_params;',
    'permission_updates.rs': 'use poem_i18n::{t, t_with_params};',
}
UPGRADE = {'config_assist.rs': ('use poem_i18n::t;', 'use poem_i18n::{t, t_with_params};'),
           'agents.rs': ('use poem_i18n::t_with_params;', 'use poem_i18n::{t, t_with_params};')}

files, en, zh = {}, {}, {}
def load(f):
    if f not in files:
        files[f] = open(SRC + f, encoding='utf-8', newline='').read()
    return files[f]

for f, old, new, key, e, z in E:
    s = load(f)
    crlf = CRLF in s
    o = old.replace(LF, CRLF) if crlf else old
    n = new.replace(LF, CRLF) if crlf else new
    # 同一旧文本可能合法出现多次（如 yesSession），全部替换
    cnt = s.count(o)
    if cnt < 1:
        sys.exit(f'NOT FOUND {f}: {old[:70]!r}')
    files[f] = s.replace(o, n)
    if key in en and en[key] != e:
        sys.exit('KEY CONFLICT ' + key)
    en[key] = e; zh[key] = z

for f, imp in IMPORTS.items():
    s = load(f)
    if 'use poem_i18n' in s: continue
    i = s.index(LF + 'use ') + 1
    files[f] = s[:i] + imp + (CRLF if CRLF in s else LF) + s[i:]
for f, (a, b) in UPGRADE.items():
    s = load(f)
    if a in s: files[f] = s.replace(a, b)

for f, s in files.items():
    open(SRC + f, 'w', encoding='utf-8', newline='').write(s)
json.dump({'en': en, 'zh': zh}, open('D:/poem/poemcomputer/i18n_migration/fragments/L2.json', 'w', encoding='utf-8'), ensure_ascii=False, indent=2)
print('ok', len(en), 'keys', len(files), 'files')
