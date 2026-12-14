import json, sys
SRC = 'D:/poem/poemcomputer/crates/poem-cli/src/tui_app.rs'
LF = chr(10); CRLF = chr(13) + chr(10)
s = open(SRC, encoding='utf-8', newline='').read()
crlf = CRLF in s
E = [
 ('format!("{mode} · 本会话始终同意")',
  't_with_params("cli.tui.statusAlwaysAllowSession", &[("mode", &mode)])',
  'tui.statusAlwaysAllowSession', '{mode} · Always allow this session', '{mode} · 本会话始终同意'),
 ('format!("Sandbox permission requested for {host}")',
  't_with_params("cli.tui.sandboxRequested", &[("host", host)])',
  'tui.sandboxRequested', 'Sandbox permission requested for {host}', '已请求 {host} 的沙箱权限'),
 ('format!("Sandbox permission requested for {host} via worker {worker_name}")',
  't_with_params("cli.tui.sandboxRequestedViaWorker", &[("host", host), ("worker", worker_name)])',
  'tui.sandboxRequestedViaWorker', 'Sandbox permission requested for {host} via worker {worker}', '已通过工作进程 {worker} 请求 {host} 的沙箱权限'),
 ('''let decision = if allow { "allow" } else { "deny" };
    format!("Sandbox permission {decision} for {host} (persist={persist})")''',
  '''let key = if allow { "cli.tui.sandboxAllowed" } else { "cli.tui.sandboxDenied" };
    t_with_params(key, &[("host", host), ("persist", &persist.to_string())])''',
  None, None, None),
 ('format!("create team: {}", team_name_from_tool_input(input_json))',
  't_with_params("cli.tui.toolCreateTeam", &[("name", &team_name_from_tool_input(input_json))])',
  'tui.toolCreateTeam', 'create team: {name}', '创建团队：{name}'),
 ('"TeamDelete" => "cleanup team: current".to_string(),', '"TeamDelete" => t("cli.tui.toolCleanupTeam"),',
  'tui.toolCleanupTeam', 'cleanup team: current', '清理团队：当前'),
 ('"Updated plan".to_string()', 't("cli.tui.toolUpdatedPlan")', 'tui.toolUpdatedPlan', 'Updated plan', '已更新计划'),
 ('"Read agent output".to_string()', 't("cli.tui.toolReadAgentOutput")', 'tui.toolReadAgentOutput', 'Read agent output', '读取智能体输出'),
 ('"Reading Plan".to_string()', 't("cli.tui.toolReadingPlan")', 'tui.toolReadingPlan', 'Reading Plan', '读取计划'),
]
extra = {
 'cli.tui.sandboxAllowed': ('Sandbox permission allow for {host} (persist={persist})', '已允许 {host} 的沙箱权限（persist={persist}）'),
 'cli.tui.sandboxDenied': ('Sandbox permission deny for {host} (persist={persist})', '已拒绝 {host} 的沙箱权限（persist={persist}）'),
}
en, zh = {}, {}
for old, new, key, e, z in E:
    o = old.replace(LF, CRLF) if crlf else old
    n = new.replace(LF, CRLF) if crlf else new
    c = s.count(o)
    if c < 1: sys.exit('NOT FOUND ' + old[:60])
    s = s.replace(o, n)
    if key: en['cli.' + key] = e; zh['cli.' + key] = z
for k, (e, z) in extra.items(): en[k] = e; zh[k] = z
open(SRC, 'w', encoding='utf-8', newline='').write(s)
json.dump({'en': en, 'zh': zh}, open('D:/poem/poemcomputer/i18n_migration/fragments/L3.json', 'w', encoding='utf-8'), ensure_ascii=False, indent=2)
print('ok', len(en))
