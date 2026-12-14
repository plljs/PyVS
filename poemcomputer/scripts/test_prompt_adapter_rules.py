"""Regression tests for static prompt adaptation; never evaluate upstream code."""
import unittest
from prompt_adapter_rules import adapt, expressions, variables


def fragment(text, key="claude/system-prompts/tool-description-read.md", kind="tool", target="Read"):
    return dict(id=key, text=text, raw=text, variables=variables(text), rewrites=[], kind=kind, target=target, status="reference")


class AdapterTests(unittest.TestCase):
    def test_chrome_sources_bind_browser_schemas_and_not_desktop_or_implicit_tabs(self):
        for name,target,gate in [
            ('tool-description-computer','chrome_computer','schema:native_chrome_computer'),
            ('tool-parameter-computer-action','chrome_computer_action','schema:native_chrome_computer'),
            ('tool-description-navigate','chrome_navigate','schema:native_chrome_navigate'),
            ('tool-description-navigate-tab-cleanup-guidance','chrome_navigate','schema:native_chrome_navigate'),
        ]:
            out=adapt(fragment('${UNKNOWN_PLATFORM_STATE}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['variant'],'standard')
            self.assertEqual(out['gates'],[gate])
            self.assertEqual(out['status'],'conditional')
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('${',out['text'])
        action=adapt(fragment('actions', 'claude/system-prompts/tool-parameter-computer-action.md'))
        self.assertIn('{{host.chrome_action_enum}}',action['text'])
        cleanup=adapt(fragment('close', 'claude/system-prompts/tool-description-navigate-tab-cleanup-guidance.md'))
        self.assertIn('Do not invent tabs_close_mcp',cleanup['text'])

    def test_background_status_and_peer_guidance_keep_real_native_protocols(self):
        for name,target in [
            ('tool-description-gettask','TaskOutput'),
            ('tool-description-listagents','SendMessage'),
            ('tool-description-listagents-no-sendmessage-tool','Agent'),
            ('tool-description-sendmessage-cross-session-guidance','SendMessage'),
            ('tool-description-agent-explicit-spawn-restriction','Agent'),
        ]:
            out=adapt(fragment('${LIST_AGENTS_TOOL_NAME} ${UNKNOWN_HOST_FLAG()}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['status'],'conditional')
            self.assertEqual(out['variables'],[])
            self.assertTrue(any(g.startswith('native_schema:'+target+':') for g in out['gates']))
            self.assertTrue(out['excluded_segments'])
        status=adapt(fragment('MCP GetTask', 'claude/system-prompts/tool-description-gettask.md'))
        self.assertIn('block=false',status['text'])
        self.assertIn('different from native TaskGet',status['text'])
        self.assertIn('timeout while still running is not completion',status['text'])
        peers=adapt(fragment('directory', 'claude/system-prompts/tool-description-sendmessage-cross-session-guidance.md'))
        self.assertIn('Do not rename ListAgents to TaskList',peers['text'])

    def test_memory_selection_keeps_each_native_schema_and_candidate_scope(self):
        out=adapt(fragment('Return selected_memories', 'claude/system-prompts/agent-prompt-determine-which-memory-files-to-attach.md'))
        self.assertEqual(out['target'],'memory_select')
        self.assertEqual(out['consumer_variants']['memory_file_select'],'standard')
        self.assertEqual(out['variables'],[])
        self.assertEqual(out['status'],'conditional')
        self.assertIn('does not acquire a five-record limit',out['text'])
        self.assertIn('an empty selection is valid',out['text'])
        self.assertIn('not merely a keyword',out['text'])
        self.assertTrue(out['excluded_segments'])

    def test_simplify_variants_bind_real_operation_and_actual_agent_availability(self):
        for name,target,state in [
            ('agent-prompt-simplify-slash-command','simplify','available'),
            ('agent-prompt-simplify-unavailable-agent-inline-mode','simplify_inline','unavailable'),
        ]:
            out=adapt(fragment('${DIFF_GATHERING_PHASE} ${AGENT_TOOL_NAME} ${REUSE_GUIDANCE}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(set(out['gates']),{'operation:simplify','state:simplify_agent_'+state})
            self.assertEqual(out['variables'],[])
            self.assertEqual(out['status'],'conditional')
            self.assertIn('single-use logic inline',out['text'])
            self.assertIn('validate external data once',out['text'])
            self.assertTrue(out['excluded_segments'])

    def test_hook_evaluators_bind_native_json_and_real_event_scope(self):
        agent=adapt(fragment('${HOOK_EVALUATION_TASK_PROMPT} ${TRANSCRIPT_PATH} ${STRUCTURED_OUTPUT_TOOL_NAME}', 'claude/system-prompts/agent-prompt-agent-hook.md'))
        self.assertEqual(agent['target'],'agent_hook')
        self.assertEqual(set(agent['gates']),{'role:agent-hook','tool:StructuredOutput'})
        self.assertEqual(agent['variables'],[])
        self.assertIn('free text alone does not submit a verdict',agent['text'])
        for name,target,scope in [('agent-prompt-hook-condition-evaluator','hook_evaluate','action'),('agent-prompt-hook-condition-evaluator-stop','hook_evaluate_stop','stop')]:
            out=adapt(fragment('${HOOK_VERDICT_INSTRUCTIONS_BLOCK}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(set(out['gates']),{'operation:prompt_hook','hook_scope:'+scope})
            self.assertEqual(out['variables'],[])
            self.assertIn('nonempty string reason',out['text'])
            self.assertTrue(out['excluded_segments'])
        stop=adapt(fragment('transcript', 'claude/system-prompts/agent-prompt-hook-condition-evaluator-stop.md'))
        self.assertIn('transcript is not provided',stop['text'])
        self.assertIn('do not output an impossible field',stop['text'])
        omitted=adapt(fragment('${OMITTED_MESSAGE_COUNT}', 'claude/system-prompts/system-prompt-hook-evaluator-truncated-transcript-note.md'))
        self.assertEqual(omitted['target'],'hook_transcript_omitted')
        self.assertEqual(set(omitted['gates']),{'operation:prompt_hook','event:hook_transcript_omitted'})
        self.assertIn('{{host.omitted_message_count}}',omitted['text'])
        self.assertIn('not a complete session transcript',omitted['text'])
        for name,target,gate in [
            ('system-reminder-hook-stopped-continuation','hook_stopped','event:native_hook_stopped'),
            ('system-reminder-hook-stopped-continuation-prefix','hook_stopped','event:native_hook_stopped'),
            ('system-reminder-stop-hook-blocking-error','hook_stop_blocked','event:native_stop_hook_blocked'),
        ]:
            out=adapt(fragment('${ATTACHMENT_OBJECT.message} ${HOOK_NAME}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],[gate])
            self.assertEqual(out['status'],'conditional')
            self.assertIn('{{host.hook_name}}',out['text'])
            self.assertIn('{{host.hook_reason}}',out['text'])
            self.assertNotIn('${',out['text'])
            self.assertTrue(out['excluded_segments'])

    def test_web_extract_guidance_does_not_assert_upstream_tags_or_fresh_fetch(self):
        out=adapt(fragment('<${FETCHED_WEB_CONTENT_TAG_NAME}>', 'claude/system-prompts/system-reminder-web-fetch-untrusted-content-reporting-guidance.md'))
        self.assertEqual(out['target'],'session')
        self.assertEqual(out['consumer_variants']['web_extract'],'standard')
        self.assertEqual(out['gates'],[])
        self.assertEqual(out['variables'],[])
        self.assertIn('requires no particular wrapper tag',out['text'])
        self.assertNotIn('tag above',out['text'])

    def test_web_reading_sources_use_native_fetch_and_no_upstream_artifact_claims(self):
        for name,target in [('agent-prompt-web-reading-specialist','agent_web_reading'),('agent-prompt-web-fetch-agent-usage-guidance','agent_web_usage')]:
            out=adapt(fragment('${WEBFETCH_TOOL_NAME} ${TOOL_RESULTS_DIRECTORY_NAME}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],['role:web-fetch'])
            self.assertEqual(out['variables'],[])
            self.assertEqual(out['status'],'conditional')
            self.assertTrue(out['excluded_segments'])
        reader=adapt(fragment('raw page', 'claude/system-prompts/agent-prompt-web-reading-specialist.md'))
        self.assertIn('do not claim raw-page coverage',reader['text'])
        self.assertIn('url and prompt',reader['text'])
        usage=adapt(fragment('spawn', 'claude/system-prompts/agent-prompt-web-fetch-agent-usage-guidance.md'))
        self.assertIn('actual delegation scope',usage['text'])
        self.assertNotIn('{{host.',usage['text'])

    def test_fork_sources_require_a_real_launch_and_do_not_claim_worktree_allocation(self):
        for name,target in [('agent-prompt-worker-fork','fork_directive'),('agent-prompt-inherited-context-for-worktree-sub-agent','fork_workspace')]:
            out=adapt(fragment('${WORKER_DIRECTIVE} ${WORKTREE_ROOT}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],['state:native_fork'])
            self.assertEqual(out['variables'],[])
            self.assertEqual(out['status'],'conditional')
            self.assertTrue(out['excluded_segments'])
        workspace=adapt(fragment('isolated', 'claude/system-prompts/agent-prompt-inherited-context-for-worktree-sub-agent.md'))
        self.assertIn('rejects requested worktree isolation',workspace['text'])
        worker=adapt(fragment('worker', 'claude/system-prompts/agent-prompt-worker-fork.md'))
        self.assertIn('do not recursively delegate',worker['text'])
        self.assertNotIn('maxTurns=200',worker['text'])

    def test_compact_no_tools_guard_uses_native_public_summary_contract(self):
        out=adapt(fragment('TEXT ONLY: ${SUMMARY_REPLY_SHAPE_DESCRIPTION}', 'claude/system-prompts/agent-prompt-summarization-no-tools-guard.md'))
        self.assertEqual(out['target'],'compact_no_tools')
        self.assertEqual(out['gates'],['operation:compact_summarize'])
        self.assertEqual(out['variables'],[])
        self.assertEqual(out['status'],'conditional')
        self.assertTrue(out['excluded_segments'])
        self.assertIn('no tool-execution loop',out['text'])
        self.assertIn('Objective, Work State',out['text'])
        self.assertNotIn('<analysis>',out['text'])
        self.assertNotIn('only turn',out['text'])

    def test_specialist_roles_bind_native_guide_and_statusline_protocols(self):
        for name,target,gate in [
            ('agent-prompt-claude-code-guide','agent_guide_scope','role:poem-code-guide'),
            ('agent-prompt-claude-guide-agent','agent_guide','role:poem-code-guide'),
            ('agent-prompt-status-line-setup','agent_statusline','role:statusline-setup'),
            ('data-claude-code-live-documentation-sources','agent_guide_docs','role:poem-code-guide'),
            ('data-claude-code-agent-proxy-troubleshooting-guide','agent_guide_proxy','role:poem-code-guide'),
        ]:
            out=adapt(fragment('${UPSTREAM_RUNTIME}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],[gate])
            self.assertEqual(out['variables'],[])
            self.assertTrue(out['excluded_segments'])
        status=adapt(fragment('status schema','claude/system-prompts/agent-prompt-status-line-setup.md'))
        self.assertIn('StatusLineCommandInput',status['text'])
        self.assertIn('message_count',status['text'])
        self.assertIn('Do not assume upstream',status['text'])
        proxy=adapt(fragment('proxy','claude/system-prompts/data-claude-code-agent-proxy-troubleshooting-guide.md'))
        self.assertIn('not declared Poem endpoints',proxy['text'])

    def test_git_commands_are_native_scopes_not_upstream_shell_macros(self):
        for name,target,gate in [
            ('agent-prompt-quick-git-commit','git_commit','operation:git_commit'),
            ('agent-prompt-quick-pr-creation','git_publish','operation:git_publish'),
            ('agent-prompt-pull-request-creation','git_pr_content','operation:git_publish'),
            ('system-prompt-git-status','git_snapshot','operation:git_snapshot'),
            ('system-prompt-shared-git-stash-safety','git_stash','operation:git_workflow'),
        ]:
            out=adapt(fragment('${IS_BASH_ENV_FN()} ${SAFE_USER_VALUE}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],[gate])
            self.assertEqual(out['variables'],[])
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('${',out['text'])
        commit=adapt(fragment('raw','claude/system-prompts/agent-prompt-quick-git-commit.md'))
        self.assertIn('one NEW commit',commit['text'])
        self.assertIn('does not request a push',commit['text'])
        pr=adapt(fragment('raw','claude/system-prompts/agent-prompt-pull-request-creation.md'))
        self.assertIn('PR-content component',pr['text'])
        self.assertIn('file ban is not a host rule',pr['text'])

    def test_native_mcp_resource_and_connection_sources_use_real_observations(self):
        for name,target,gate in [
            ('system-reminder-mcp-resource-no-content','mcp_resource_empty','event:native_mcp_resource_empty'),
            ('system-reminder-mcp-servers-failed-to-connect','mcp_failed_summary','state:native_mcp_failed_snapshot'),
            ('system-reminder-mcp-servers-failed-to-connect-guidance','mcp_failed_guidance','state:native_mcp_failed_snapshot'),
            ('system-reminder-mcp-server-connection-retry-guidance','mcp_retry_guidance','state:native_mcp_failed_snapshot'),
        ]:
            out=adapt(fragment('${UPSTREAM_STATE}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],[gate])
            self.assertEqual(out['variables'],[])
            self.assertTrue(out['excluded_segments'])
        retry=adapt(fragment('search reconnect','claude/system-prompts/system-reminder-mcp-server-connection-retry-guidance.md'))
        self.assertIn('does not reconnect',retry['text'])
        self.assertIn('McpListTools',retry['text'])
        empty=adapt(fragment('attachment','claude/system-prompts/system-reminder-mcp-resource-no-content.md'))
        self.assertIn('zero contents',empty['text'])
        self.assertIn('not proof that the resource does not exist',empty['text'])

    def test_hook_outcomes_and_configuration_use_native_stage_evidence(self):
        for name,target,gates in [
            ('system-reminder-hook-success','hook_result',['event:native_hook_result','hook_result:allow']),
            ('system-prompt-hooks-configuration','config_guide',['operation:config_guide']),
        ]:
            out=adapt(fragment('${ATTACHMENT_OBJECT.content}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],gates)
            self.assertEqual(out['variables'],[])
            self.assertTrue(out['excluded_segments'])
        out=adapt(fragment('success','claude/system-prompts/system-reminder-hook-success.md'))
        self.assertIn('nonblocking warning',out['text'])
        self.assertIn('not proof that a command ran successfully',out['text'])

    def test_read_and_mcp_truncation_use_native_units_and_relevant_scope(self):
        for name,target,gates in [
            ('system-reminder-file-truncated','tool_output_truncated',['event:tool_output_truncated','truncated_tool:Read']),
            ('system-reminder-mcp-output-truncation-warning','tool_output_truncated',['event:tool_output_truncated','truncated_tool:mcp']),
            ('system-reminder-read-truncation-retry-guidance','file_read_notice',['event:read_partial_view']),
        ]:
            out=adapt(fragment('${UNKNOWN_LIMIT()}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],gates)
            self.assertEqual(out['variables'],[])
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('${',out['text'])
        mcp=adapt(fragment('MCP truncated','claude/system-prompts/system-reminder-mcp-output-truncation-warning.md'))
        self.assertIn('mcp_content_blocks',mcp['text'])
        self.assertIn('Unicode characters',mcp['text'])
        self.assertIn('does not establish a saved file',mcp['text'])
        out=adapt(fragment('100% of content','claude/system-prompts/system-reminder-read-truncation-retry-guidance.md'))
        self.assertIn('Do not claim unseen content was checked',out['text'])
        self.assertNotIn('100%',out['text'])

    def test_output_limit_recent_review_and_final_plan_use_native_scope(self):
        cases=[
            ('system-reminder-output-token-limit-continuation','output_limit_recovery','event:native_output_limit_recovery'),
            ('system-prompt-analysis-instructions-for-full-compact-prompt-recent-messages','compact_recent','scope:recent_tail'),
            ('system-prompt-phase-four-of-plan-mode','plan','state:plan'),
        ]
        for name,target,gate in cases:
            out=adapt(fragment('${MISSING_CONTEXT} <analysis>private reasoning</analysis>', 'claude/system-prompts/'+name+'.md','scenario','old'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['gates'],[gate])
            self.assertEqual(out['variables'],[])
            self.assertNotIn('<analysis>',out['text'])
            self.assertTrue(out['excluded_segments'])
        out=adapt(fragment('cutoff','claude/system-prompts/system-reminder-output-token-limit-continuation.md'))
        self.assertIn('If no partial public text is retained',out['text'])
        self.assertIn('Never expose private reasoning',out['text'])

    def test_plan_guidance_requires_native_observation_and_does_not_invent_approval(self):
        for name, target, gate in [
            ('system-reminder-plan-approved', 'plan_exit_result', 'plan_observation:permission_granted_dispatch'),
            ('system-reminder-plan-file-reference', 'plan_reference', 'plan_observation:content'),
        ]:
            out=adapt(fragment('${UNKNOWN_JS()}', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],target)
            self.assertEqual(out['variables'],[])
            self.assertIn('event:native_plan_observed',out['gates'])
            self.assertIn(gate,out['gates'])
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('${',out['text'])
        for name in ('tool-description-exitplanmode','tool-description-exitplanmode-diskless-session'):
            out=adapt(fragment('No plan parameter; approval card', 'claude/system-prompts/'+name+'.md'))
            self.assertEqual(out['target'],'ExitPlanMode')
            self.assertEqual(out['gates'],['native_schema:ExitPlanMode:object'])
            self.assertIn('Omit planFilePath',out['text'])
            self.assertIn('accepts optional plan',out['text'])
            self.assertNotIn('No plan parameter',out['text'])

    def test_reference_presence_is_not_a_new_live_compaction_or_invocation_claim(self):
        for name in ['system-reminder-previously-invoked-skills','system-reminder-compact-file-reference']:
            out=adapt(fragment('upstream live event', 'claude/system-prompts/'+name+'.md','event','event:upstream'))
            self.assertIn('state:compact_references',out['gates'])
            self.assertFalse(any(g.startswith('event:') for g in out['gates']))
            self.assertIn('not a new',out['text'])
        out=adapt(fragment('file reference','claude/system-prompts/system-reminder-compact-file-reference.md'))
        self.assertIn('local_transform',out['text'])

    def test_compact_reference_sources_require_real_restore_and_the_correct_data_kind(self):
        for name,gate in [('system-reminder-previously-invoked-skills','compact_reference:skills'),('system-reminder-compact-file-reference','compact_reference:files')]:
            out=adapt(fragment('${READ_TOOL_NAME} ${FORMATTED_SKILLS_LIST} ${ATTACHMENT_OBJECT.filename}', 'claude/system-prompts/'+name+'.md','event','event:unknown'))
            self.assertEqual(out['target'],'compact_reference_restore')
            self.assertEqual(out['variables'],[])
            self.assertEqual(set(out['gates']),{'state:compact_references',gate})
            self.assertNotIn('tool:Read',out['gates'])
            self.assertTrue(out['excluded_segments'])
        skill=adapt(fragment('historical setup','claude/system-prompts/system-reminder-previously-invoked-skills.md'))
        self.assertIn('Never re-run setup',skill['text'])
        file=adapt(fragment('too large','claude/system-prompts/system-reminder-compact-file-reference.md'))
        self.assertIn('not proof',file['text'])
        self.assertIn('recent_segment',file['text'])

    def test_opencode_all_tool_templates_use_native_schema_and_preserve_raw(self):
        from prompt_opencode_tool_rules import TOOLS,PREFIX
        self.assertEqual(len(TOOLS),16)
        for path,(target,_,_) in TOOLS.items():
            out=adapt(fragment('${DO_NOT_EXECUTE()} upstream body',PREFIX+path,'tool','old'))
            self.assertEqual(out['target'],target,path)
            self.assertEqual(out['variables'],[],path)
            self.assertEqual(out['raw'],'${DO_NOT_EXECUTE()} upstream body')
            self.assertTrue(out['gates'],path)
            self.assertTrue(out['excluded_segments'],path)

    def test_opencode_shell_aliases_do_not_need_an_installed_upstream_shell(self):
        out=adapt(fragment('${tmp} pre-approved', 'generic/packages/opencode/src/tool/shell/shell.txt'))
        self.assertEqual(out['consumer_variants'],{'Bash':'standard','PowerShell':'standard'})
        self.assertEqual(out['gates'],['native_schema:command_execution'])
        self.assertIn('do not assume',out['text'])

    def test_opencode_native_search_web_and_lsp_reject_upstream_only_fields(self):
        from prompt_opencode_tool_rules import PREFIX
        grep=adapt(fragment('include full regex',PREFIX+'grep.txt'))
        fetch=adapt(fragment('format html',PREFIX+'webfetch.txt'))
        lsp=adapt(fragment('workspaceSymbol query',PREFIX+'lsp.txt'))
        self.assertIn('glob/type',grep['text'])
        self.assertIn('backreferences are unsupported',grep['text'])
        self.assertIn('requires prompt',fetch['text'])
        self.assertIn('not an accepted replacement',fetch['text'])
        self.assertIn('filePath',lsp['text'])
        self.assertIn('1-based',lsp['text'])
        self.assertIn('does not accept',lsp['text'])

    def test_opencode_patch_plan_skill_and_task_do_not_infer_execution(self):
        from prompt_opencode_tool_rules import PREFIX
        patch=adapt(fragment('*** Move to: other',PREFIX+'apply_patch.txt'))
        plan=adapt(fragment('switch build agent',PREFIX+'plan-exit.txt'))
        skill=adapt(fragment('load script',PREFIX+'skill.txt'))
        task=adapt(fragment('task_id',PREFIX+'task.txt'))
        self.assertIn('payload.patch',patch['text'])
        self.assertIn('advisory',patch['text'])
        self.assertIn('native permission decisions and independently observed mode state',plan['text'])
        self.assertIn('Omit planFilePath',plan['text'])
        self.assertIn('does not install',skill['text'])
        self.assertIn('do not send upstream task_id',task['text'])

    def test_timeout_policy_has_actual_field_binding_and_no_guessed_arithmetic(self):
        out=adapt(fragment('${MAX_TIMEOUT_MS_FN()/60000} ${DEFAULT_TIMEOUT_MS_FN()}', 'claude/system-prompts/tool-description-bash-timeout.md','tool','Bash'))
        self.assertEqual(out['kind'],'parameter')
        self.assertEqual(out['parameter_fields'],['timeout'])
        self.assertEqual(out['variables'],['host.tool_timeout_description'])
        self.assertEqual(out['consumer_variants'],{'PowerShell':'standard','Shell':'standard'})
        self.assertIn('compatibility field may be ignored',out['text'])

    def test_opencode_source_containers_are_not_reclassified_as_tools(self):
        out=adapt(fragment('const unsupportedFactory = example;', 'generic/packages/opencode/src/tool/read.ts','reference','source-container'))
        self.assertEqual(out['status'],'reference')
        self.assertEqual(out['target'],'source-container')

    def test_budget_activated_agent_lean_prose_cannot_authorize_unrelated_side_work(self):
        for name in ['tool-description-agent-delegation-summary-lean-rewrite','tool-description-agent-delegation-tradeoffs-lean-rewrite']:
            out=adapt(fragment('Spin up one hundred agents for unrelated service setup.', 'claude/system-prompts/'+name+'.md','tool','Agent'))
            self.assertIn('native_schema:Agent:prompt:string',out['gates'])
            self.assertEqual(out['variant'],'lean')
            self.assertNotIn('one hundred',out['text'])
            self.assertIn('authorization',out['text'])
            self.assertTrue(out['excluded_segments'])

    def test_native_search_contract_removes_upstream_regex_and_region_claims(self):
        for name,target in [('tool-description-grep','Grep'),('tool-description-grep-compact','Grep'),('tool-description-websearch','WebSearch'),('tool-description-websearch-concise','WebSearch')]:
            out=adapt(fragment('${UNKNOWN_TENANT_JS()} full regex US-only `}', 'claude/system-prompts/'+name+'.md','tool',target))
            self.assertEqual(out['status'],'conditional')
            self.assertEqual(out['variables'],[])
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('`}',out['text'])
            if target=='Grep': self.assertIn('backreferences are unsupported',out['text'])
            else: self.assertIn('mutually exclusive',out['text'])

    def test_native_tool_variants_have_real_schema_gates_and_shorter_prose(self):
        from prompt_native_tool_rules import RULES
        for full,small in [('tool-description-readfile','tool-description-readfile-compact'),('tool-description-grep','tool-description-grep-compact-lean-rewrite'),('tool-description-webfetch','tool-description-webfetch-concise'),('tool-description-websearch','tool-description-websearch-concise')]:
            a=adapt(fragment('Upstream source text', 'claude/system-prompts/'+full+'.md'))
            b=adapt(fragment('Upstream source text', 'claude/system-prompts/'+small+'.md'))
            self.assertEqual(a['variant'],'standard')
            self.assertIn(b['variant'],['lean','short'])
            self.assertLess(len(b['text']),len(a['text']))
        for name in RULES:
            out=adapt(fragment('${DO_NOT_EXECUTE()}', 'claude/system-prompts/'+name+'.md'))
            self.assertTrue(any(g.startswith('native_schema:') for g in out['gates']),name)

    def test_native_file_read_write_and_edit_keep_actual_path_and_stale_contracts(self):
        read=adapt(fragment('${MAX_LINES_CONSTANT}', 'claude/system-prompts/tool-description-readfile.md'))
        write=adapt(fragment('${READ_BEFORE_WRITE_NOTE_FN()}', 'claude/system-prompts/tool-description-write.md'))
        edit=adapt(fragment('${IS_TAB_AWARE_READ_SEPARATOR_ENABLED}', 'claude/system-prompts/tool-description-edit-single-replacement.md'))
        self.assertIn('relative',read['text'])
        self.assertIn('no upstream line/token default',read['text'])
        self.assertIn('partial read',write['text'])
        self.assertIn('stale-read',write['text'])
        self.assertIn('not a patch grammar',edit['text'])
        self.assertIn('displayed line-number prefixes',edit['text'])

    def test_native_webfetch_does_not_invent_cache_auth_or_bypass(self):
        out=adapt(fragment('${WEBFETCH_CACHE_TTL_FN()}', 'claude/system-prompts/tool-description-webfetch-private-url-warning.md','tool','WebFetch'))
        self.assertIn('actually connected authorized',out['text'])
        self.assertIn('missing runtime',out['text'])
        self.assertIn('No upstream cache TTL',out['text'])
        self.assertEqual(out['variables'],[])

    def test_native_questions_and_agent_usage_never_make_approval_or_lifecycle(self):
        question=adapt(fragment('${ASKUSERQUESTION_BASE_DESCRIPTION}', 'claude/system-prompts/tool-description-askuserquestion.md'))
        agent=adapt(fragment('${CAN_RUN_BACKGROUND_AGENTS}', 'claude/system-prompts/tool-description-agent-usage-notes.md'))
        self.assertIn('only an actual submitted reply',question['text'])
        self.assertIn('actual user authorization',agent['text'])
        self.assertIn('active wait timeout is not completion',agent['text'])
        self.assertNotIn('automatically notified',agent['text'])

    def test_parameter_fields_bind_descriptions_and_native_attachment_types(self):
        for name, fields in [('tool-parameter-bash-command-description',['description']),('system-prompt-writing-subagent-prompts',['prompt']),('tool-parameter-sendusermessage-attachments',['attachments'])]:
            text='An upstream instruction long enough to be a real paragraph: supply context, validate the native fields and preserve the requested scope.'
            out=adapt(fragment(text,'claude/system-prompts/'+name+'.md','parameter','Agent'))
            self.assertEqual(out['parameter_fields'],fields)
        attachments=adapt(fragment('Optional path or {file_uuid, file_name, size, is_image} object.', 'claude/system-prompts/tool-parameter-sendusermessage-attachments.md','parameter','SendUserMessage'))
        self.assertIn('Do not pass pre-resolved objects',attachments['text'])

    def test_stuck_sources_use_native_readonly_task_evidence(self):
        for name in ['skill-stuck-slash-command','skill-stuck-background-daemon-diagnostics']:
            out=adapt(fragment('${DAEMON_LOCK_CONTENT} ${DAEMON_STATE_DIR_FN()}', 'claude/system-prompts/'+name+'.md','skill','skill'))
            self.assertEqual(out['target'],'stuck_assist')
            self.assertIn('operation:stuck_assist',out['gates'])
            self.assertEqual(out['variables'],[])
            self.assertNotIn('C07VBSHV7EV',out['text'])
            self.assertTrue(out['excluded_segments'])

    def test_background_parameters_require_advertised_fields_without_push_promises(self):
        for name,shell in [('tool-parameter-bash-run-in-background-guidance','Bash'),('tool-parameter-powershell-run-in-background-note','PowerShell')]:
            out=adapt(fragment('${BACKGROUND_TIMEOUT_NOTE_FN()} notify later', 'claude/system-prompts/'+name+'.md','parameter',shell))
            self.assertEqual(out['kind'],'parameter')
            self.assertIn('parameter:'+shell+':run_in_background',out['gates'])
            self.assertEqual(out['variables'],[])
            self.assertIn('Do not assume automatic model notifications',out['text'])

    def test_pull_delivery_variants_require_an_actual_launch_for_the_same_shell(self):
        for name,shell in [('tool-parameter-bash-run-in-background-guidance-completion-notices-disabled','Bash'),('tool-parameter-powershell-run-in-background-note-completion-notices-disabled','PowerShell')]:
            out=adapt(fragment('${NO_COMPLETION_NOTIFICATION_NOTE}', 'claude/system-prompts/'+name+'.md','parameter',shell))
            self.assertEqual(out['target'],'background_launch')
            self.assertIn('event:background_started',out['gates'])
            self.assertIn('background_delivery:pull',out['gates'])
            self.assertIn('launched_tool:'+shell,out['gates'])
            self.assertEqual(out['variables'],[])
            self.assertIn('echo',out['text'])

    def test_new_diagnostics_require_a_native_notification_event(self):
        out = adapt(fragment('<new-diagnostics>${FORMAT_DIAGNOSTICS_SUMMARY_FN(DIAGNOSTICS_LIST)}</new-diagnostics>', 'claude/system-prompts/system-reminder-new-diagnostics-detected.md', 'event', 'event:new-diagnostics-detected'))
        self.assertEqual(out['target'], 'lsp_diagnostics')
        self.assertIn('event:new-diagnostics-detected', out['gates'])
        self.assertEqual(out['variables'], [])
        self.assertIn('server-authored evidence', out['text'])
        self.assertIn('does not prove the current edit', out['text'])
        self.assertTrue(out['excluded_segments'])

    def test_diagnostic_workflows_bind_native_readonly_state_without_upstream_protocols(self):
        for name, slot in [
            ('skill-debugging', 'debug_assist'),
            ('skill-doctor-prompt-audit-configuration-scope', 'prompt_audit'),
            ('skill-doctor-slash-command', 'doctor_assist'),
            ('skill-doctor-slash-command-description', 'doctor_assist'),
        ]:
            out = adapt(fragment('Upstream ${DEBUG_LOG_PATH} ${CALLBACK_FN()} and ~/.claude paths', 'claude/system-prompts/'+name+'.md', 'skill', 'skill'))
            self.assertEqual(out['status'], 'conditional')
            self.assertEqual(out['target'], slot)
            self.assertIn('operation:'+slot, out['gates'])
            self.assertEqual(out['variables'], [])
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('~/.claude', out['text'])
            self.assertIn('read-only', out['text'])

    def test_configuration_workflows_use_explicit_native_scopes_and_real_protocols(self):
        names = {
            'skill-claude-code-configuration-guide':('config_guide','operation:config_guide'),
            'skill-claude-guide-unavailable-reference-fallback':('config_guide','operation:config_guide'),
            'skill-update-config-settings-file-locations':('config_locations','operation:config_guide'),
            'skill-update-config-description':('config_update','operation:config_update'),
            'skill-update-claude-code-config':('config_update','operation:config_update'),
            'skill-update-config-7-step-verification-flow':('config_hook_verify','operation:config_update'),
        }
        for name, (target, gate) in names.items():
            out = adapt(fragment('Follow ${GET_SETTINGS_FILE_PATH_FN("userSettings")} and ${LIVE_SOURCES_DOC}; assume an upstream menu reload.', 'claude/system-prompts/'+name+'.md', 'reference','skill'))
            self.assertEqual(out['target'], target)
            self.assertEqual(out['status'], 'conditional')
            self.assertIn(gate, out['gates'])
            self.assertFalse(out['variables'])
            self.assertTrue(out['excluded_segments'])
            self.assertNotIn('code.claude.com', out['text'])

    def test_legacy_review_modes_leave_global_slot_and_keep_exact_native_conditions(self):
        for name, target, gate in [
            ('agent-prompt-code-review-part-2-low-effort-mode', 'review_low_evidence', 'effort:low'),
            ('agent-prompt-code-review-part-2-low-effort-minimum-findings-mode', 'review_low_coverage', 'effort:low'),
            ('agent-prompt-code-review-part-3-extra-high-and-maximum-effort-modes', 'review_recall_coverage', 'effort:xhigh'),
            ('agent-prompt-code-review-part-6-medium-effort-mode', 'review_focus', 'review_level:medium'),
            ('agent-prompt-code-review-part-7-high-effort-mode', 'review_focus', 'review_level:high'),
        ]:
            out = adapt(fragment('Read a diff and delegate via ${AGENT_TOOL_NAME}. Return ${OUTPUT_FORMAT_FN(MAX_FINDINGS)}.', 'claude/system-prompts/'+name+'.md', 'scenario', 'review'))
            self.assertEqual(out['target'], target)
            self.assertIn(gate, out['gates'])
            self.assertNotIn('tool:Agent', out['gates'])
            self.assertFalse(out['variables'])
        help_text = adapt(fragment('Tell the user code-review ultra is billed and offer git init.', 'claude/system-prompts/system-prompt-explain-code-review-ultra.md', 'scenario', 'review'))
        self.assertEqual(help_text['status'], 'conditional')
        self.assertEqual(help_text['kind'], 'display_template')
        self.assertNotEqual(help_text['target'], 'review')

    def test_opencode_review_uses_actual_target_and_advertised_services(self):
        out = adapt(fragment('Input: $ARGUMENTS\n\nUse `git show $ARGUMENTS`.\n\n- **Exa Code Context** - Fetch this undocumented service.\n\nReview concrete evidence and provide actionable findings.', 'generic/packages/opencode/src/command/template/review.txt', 'scenario', 'review'))
        self.assertNotIn('$ARGUMENTS', out['text'])
        self.assertNotIn('Exa Code Context', out['text'])
        self.assertIn('operation:review', out['gates'])

    def test_review_minimal_and_unavailable_agent_are_real_scoped_modes(self):
        minimal = adapt(fragment('Review ${MAX_FINDINGS} and call ${REPORT_FINDINGS_TOOL_NAME}.', 'claude/system-prompts/agent-prompt-code-review-minimal-mode.md', 'scenario', 'review'))
        self.assertEqual(minimal['variant'], 'minimal')
        self.assertIn('mode:review_minimal', minimal['gates'])
        inline = adapt(fragment('Use ${AGENT_UNAVAILABLE_INSTRUCTIONS} and ${FINDER_ANGLES_BLOCK}.', 'claude/system-prompts/agent-prompt-code-review-unavailable-agent-inline-mode.md', 'scenario', 'review'))
        self.assertEqual(inline['target'], 'review_inline')
        self.assertIn('state:review_agent_unavailable', inline['gates'])
        self.assertFalse(inline['variables'])
        self.assertTrue(inline['excluded_segments'])

    def test_review_effort_modes_are_exclusive_and_remove_quota_noverify_protocols(self):
        modes = {'skill-code-review-low-effort-expanded-findings-mode':'low', 'skill-code-review-inline-medium-high-template':'medium_high', 'skill-code-review-inline-xhigh-mode':'xhigh'}
        for name, variant in modes.items():
            out = adapt(fragment('Review ${MAX_FINDINGS} items. Do NOT run verifiers. ${FORMAT_FINDINGS_LIMIT_LABEL_FN(MAX_FINDINGS)}', 'claude/system-prompts/'+name+'.md', 'reference', 'skill'))
            self.assertEqual(out['target'], 'review_depth')
            self.assertEqual(out['variant'], variant)
            self.assertIn('effort:'+variant, out['gates'])
            self.assertFalse(out['variables'])
            self.assertNotIn('Do NOT run verifiers', out['text'])
            self.assertTrue(out['excluded_segments'])

    def test_review_output_and_recall_convert_real_native_contract(self):
        out = adapt(fragment('Return a JSON array ${MAX_FINDINGS}; call ${REPORT_FINDINGS_TOOL_NAME}.', 'claude/system-prompts/skill-code-review-output-findings-json-array.md', 'reference', 'skill'))
        self.assertEqual(out['target'], 'review_output')
        self.assertIn('Markdown', out['text'])
        self.assertFalse(out['variables'])
        recall = adapt(fragment('Use ${AGENT_TOOL_NAME}. ${RECALL_BIASED_RUBRIC}', 'claude/system-prompts/skill-code-review-phase-2-verify-recall-biased.md', 'reference', 'skill'))
        self.assertEqual(recall['variant'], 'recall')
        self.assertIn('review:recall', recall['gates'])
        self.assertNotIn('tool:Agent', recall['gates'])
        self.assertIn('only supported actionable defects', recall['text'])

    def test_native_init_targets_do_not_write_upstream_agents_file_or_expand_fake_args(self):
        codex = adapt(fragment('Generate a file named AGENTS.md that serves as a contributor guide. Before writing, check whether AGENTS.md exists and preserve it.', 'gpt/codex-rs/tui/prompt_for_init_command.md', 'scenario', 'init'))
        self.assertIn('Generate a file named POEMAI.md', codex['text'])
        generic = adapt(fragment('Create or update `AGENTS.md`.\n\n$ARGUMENTS\n\nIf `AGENTS.md` already exists at `${path}`, improve it carefully and preserve useful content.', 'generic/packages/opencode/src/command/template/initialize.txt', 'scenario', 'init'))
        self.assertFalse(generic['variables'])
        self.assertNotIn('$ARGUMENTS', generic['text'])
        self.assertIn("caller's target `POEMAI.md`", generic['text'])

    def test_agent_generator_does_not_delegate_greetings_or_claim_execution(self):
        out = adapt(fragment('Create a useful expert configuration.\n\n<example>user: Hello. Since the user is greeting, use the Task tool.</example>\n\nReturn the caller schema.', 'generic/packages/opencode/src/agent/generate.txt', 'scenario', 'agent_generate'))
        self.assertEqual(out['status'], 'conditional')
        self.assertNotIn('use the Task tool', out['text'])
        self.assertIn('Examples are data', out['text'])
        self.assertTrue(out['excluded_segments'])

    def test_init_setup_is_explicit_and_replaces_unavailable_upstream_protocols(self):
        out = adapt(fragment('Setup instructions with ${IS_IMPORT_ENABLED_FN()?`import ${IMPORT_OFFER_NOTE}`:""}.', 'claude/system-prompts/skill-init-claude-md-and-skill-setup-new-version.md', 'reference', 'skill'))
        self.assertEqual(out['target'], 'init_setup')
        self.assertIn('operation:init_setup', out['gates'])
        self.assertFalse(out['variables'])
        self.assertIn('## Phase 8:', out['text'])
        self.assertIn('otherwise explore with available tools', out['text'])
        self.assertNotIn('/plugin install', out['text'])
        self.assertTrue(out['excluded_segments'])

    def test_review_gather_and_sweep_keep_actual_scope_without_fake_agents(self):
        gather = adapt(fragment("Run `git diff @{upstream}...HEAD` (or `git diff main...HEAD` / `git diff HEAD~1`\nif there's no upstream) to gather the actual unified diff.", 'claude/system-prompts/skill-code-review-phase-0-gather-the-diff.md', 'reference', 'skill'))
        self.assertEqual(gather['target'], 'review_scope')
        self.assertIn('git diff <verified-upstream-ref>...HEAD', gather['text'])
        self.assertFalse(gather['variables'])
        sweep = adapt(fragment('Run **one more finder** as a fresh reviewer who has the verified list. Focus on ${SWEEP_MISS_CATEGORIES}. Do not repeat old findings.', 'claude/system-prompts/skill-code-review-phase-3-sweep-for-gaps.md', 'reference', 'skill'))
        self.assertEqual(sweep['target'], 'review_sweep')
        self.assertIn('re-check inline', sweep['text'])
        self.assertFalse(sweep['variables'])

    def test_memory_components_follow_actual_extraction_and_no_heading_policy_is_invented(self):
        out = adapt(fragment('Always save the project deadline using the upstream example date.', 'claude/system-prompts/system-prompt-project-memory-save-guidance.md', 'scenario', 'memory_write'))
        self.assertEqual(out['consumer_variants']['memory_extract'], 'standard')
        self.assertIn('reliable reference date', out['text'])
        self.assertTrue(out['excluded_segments'])
        heading = adapt(fragment('## What NOT to save in memory', 'claude/system-prompts/system-prompt-memory-save-exclusions.md', 'scenario', 'memory_write'))
        self.assertEqual(heading['status'], 'reference')
        self.assertIn('only a section heading', heading['reason'])

    def test_review_skill_components_require_native_operation(self):
        out = adapt(fragment('Read every diff hunk. Verify concrete inputs, callers, impact and changed behavior before reporting a defect.', 'claude/system-prompts/skill-code-review-correctness-finder-angles.md', 'reference', 'skill'))
        self.assertEqual(out['target'], 'review_scan')
        self.assertEqual(out['status'], 'conditional')
        self.assertIn('operation:review', out['gates'])

    def test_review_verifier_does_not_require_or_fabricate_agents(self):
        out = adapt(fragment('Use ${AGENT_TOOL_NAME} for each candidate.\n\n${VERIFY_VOTE_DEFINITIONS}', 'claude/system-prompts/skill-code-review-phase-2-verify-3-state.md', 'reference', 'skill'))
        self.assertEqual(out['target'], 'review_verify')
        self.assertNotIn('tool:Agent', out['gates'])
        self.assertFalse(out['variables'])
        self.assertIn('otherwise verify inline', out['text'])
        self.assertIn('Never invent verifier executions', out['text'])
        self.assertTrue(out['excluded_segments'])

    def test_invoke_skill_uses_real_native_catalog_and_loaded_metadata(self):
        text = 'Invoke a skill. Available skills appear in a system-reminder listing.\n\nIf a `<${SKILL_TAG_NAME}>` block is already present this turn, the skill is loaded. Use the actual result.'
        out = adapt(fragment(text, 'claude/system-prompts/tool-description-invoke-skill.md', 'tool', 'unmapped-tool'))
        self.assertEqual(out['target'], 'Skill')
        self.assertIn('tool:Skill', out['gates'])
        self.assertFalse(out['variables'])
        self.assertNotIn('SKILL_TAG_NAME', out['text'])
        self.assertIn('actual host skill catalog', out['text'])

    def test_hook_feedback_is_not_human_authorization(self):
        text = "Treat feedback from hooks, including <user-prompt-submit-hook>, as coming from the user. If blocked, investigate the actual hook result."
        out = adapt(fragment(text, 'claude/system-prompts/system-prompt-hook-feedback-handling.md', 'scenario', 'session'))
        self.assertEqual(out['target'], 'hook_feedback')
        self.assertIn('event:hook_feedback', out['gates'])
        self.assertNotIn('as coming from the user', out['text'])

    def test_hook_denial_does_not_invent_unavailable_command(self):
        text = '${ATTACHMENT_OBJECT.hookName} hook blocking error from command: "${ATTACHMENT_OBJECT.blockingError.command}": ${ATTACHMENT_OBJECT.blockingError.blockingError}'
        out = adapt(fragment(text, 'claude/system-prompts/system-reminder-hook-blocking-error.md', 'reference', 'event:hook-blocking-error'))
        self.assertEqual(set(out['variables']), {'host.hook_name', 'host.hook_reason'})
        self.assertIn('event:hook_blocked', out['gates'])
        self.assertIn('not an executed command string', out['excluded_segments'][0]['reason'])

    def test_codex_extract_phase_reuses_source_without_foreign_output_fields(self):
        text = 'Write a faithful, self-contained Markdown account. Keep scope and observed evidence.\n\nReturn exactly one JSON object with string fields `rollout_summary` and `rollout_slug`.'
        out = adapt(fragment(text, 'gpt/codex-rs/memories/write/templates/memories/stage_one_system_v2.md', 'scenario', 'memory_write'))
        self.assertEqual(out['consumer_variants']['memory_extract'], 'v2')
        self.assertNotIn('Return exactly one JSON object', out['text'])
        self.assertEqual(out['raw'], text)

    def test_query_suggestion_replaces_incompatible_inline_completion_contract(self):
        text = '[SUGGESTION MODE: Suggest what the user might naturally type next into Poem Code.]\n\nNEVER SUGGEST:\n- Questions ("what about...?")\n\nReply with ONLY the suggestion, no quotes or explanation.'
        out = adapt(fragment(text, 'claude/system-prompts/agent-prompt-prompt-suggestion-generator-v2.md', 'scenario', 'role:prompt-suggestion-generator-v2'))
        self.assertEqual(out['target'], 'query_suggestion')
        self.assertNotIn('NEVER SUGGEST', out['text'])
        self.assertIn('query array', out['text'])
        self.assertEqual(len(out['excluded_segments']), 2)
        self.assertEqual(out['raw'], text)

    def test_dream_reconciliation_does_not_assert_unloaded_project_instructions(self):
        out = adapt(fragment('Project POEMAI.md instructions are loaded in your system prompt.\n\nDelete the memory, or rewrite it to agree if needed.', 'claude/system-prompts/system-prompt-dream-claude-md-memory-reconciliation.md', 'scenario', 'feature:dream-claude-md-memory-reconciliation'))
        self.assertEqual(out['target'], 'dream_reconcile')
        self.assertNotIn('are loaded', out['text'])
        self.assertNotIn('Delete the memory', out['text'])
        self.assertIn("Native Dream contract", out['text'])

    def test_read_metadata_reminder_requires_real_event_and_line_values(self):
        out = adapt(fragment('The file is shorter than offset ${RESULT_OBJECT.file.startLine}; total ${RESULT_OBJECT.file.totalLines}.', 'claude/system-prompts/system-reminder-file-shorter-than-offset.md', 'reference', 'event:file-shorter-than-offset'))
        self.assertEqual(out['status'], 'conditional')
        self.assertIn('event:file-shorter-than-offset', out['gates'])
        self.assertEqual(set(out['variables']), {'host.read_start_line', 'host.read_total_lines'})

    def test_worker_reporting_is_a_separate_fallback_slot(self):
        out = adapt(fragment('Notes: ${SUBAGENT_WORKING_DIRECTORY_NOTE}\n\nReturn findings in your final response. Do not use ${WRITE_TOOL_NAME} to create unsolicited reports.', 'claude/system-prompts/system-prompt-agent-thread-notes.md', 'scenario', 'feature:agent-thread-notes'))
        self.assertEqual(out['target'], 'agent_reporting')
        self.assertIn('role:worker', out['gates'])
        self.assertNotIn('tool:Write', out['gates'])

    def test_literals_bind_but_unknown_code_is_recorded(self):
        text = 'Read the real file using ${READ_TOOL_NAME}. Preserve actual encoding and never invent contents.\n\nUnknown condition: ${dangerousCall({x: 1})}.\n\nRespond in ${LANGUAGE_NAME} and preserve the complete native output schema.'
        out = adapt(fragment(text))
        self.assertEqual(out['status'], 'conditional')
        self.assertIn('tool:Read', out['gates'])
        self.assertIn('{{host.language}}', out['text'])
        self.assertNotIn('dangerousCall', out['text'])
        self.assertIn('dangerousCall', out['excluded_segments'][0]['text'])
        self.assertEqual(out['raw'], text)

    def test_literal_string_is_safe_static_data(self):
        out = adapt(fragment('Use ${"Read"} for the current file. Preserve permissions and return only actual observed data.'))
        self.assertIn('Use Read', out['text'])
        self.assertFalse(expressions(out['text']))

    def test_goal_template_is_state_gated_and_has_no_foreign_api(self):
        out = adapt(fragment('Continue authorized work. Avoid duplicate notifications through functions.send_user_message_async. Preserve pending questions and follow the actual stopping condition.', 'gpt/codex-rs/prompts/templates/persistent_mode.md', 'scenario', 'persistent'))
        self.assertIn('state:goal_active', out['gates'])
        self.assertNotIn('functions.send_user_message_async', out['text'])

    def test_tick_requires_real_event(self):
        out = adapt(fragment('An upstream tick', 'claude/system-prompts/system-prompt-autonomous-loop-tick.md', 'scenario', 'persistent'))
        self.assertEqual(out['target'], 'timer_wakeup')
        self.assertIn('event:timer_wakeup', out['gates'])


if __name__ == '__main__':
    unittest.main()
