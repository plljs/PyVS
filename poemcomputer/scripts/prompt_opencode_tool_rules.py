"""Adapt all supplied opencode tool templates to verified PoemAI protocols."""
from prompt_native_tool_rules import READ, EDIT, GREP, WEBFETCH, WEBSEARCH, AGENT, RULES

PREFIX='generic/packages/opencode/src/tool/'
TOOLS={
    'read.txt':('Read',READ,[('file_path','string')]),
    'edit.txt':('Edit',EDIT,[('file_path','string'),('old_string','string'),('new_string','string')]),
    'write.txt':('Write',RULES['tool-description-write'][2],[('file_path','string'),('content','string')]),
    'grep.txt':('Grep',GREP,[('pattern','string')]),
    'glob.txt':('Glob',
        'Find file paths with the native Glob pattern and optional path fields. Relative or omitted path resolves from the actual session workspace; native permission and ignore rules apply. Use glob patterns for filenames and Grep for file contents. Inspect actual returned paths, truncation and errors rather than assuming complete coverage or a sorting guarantee. Batch only independent useful lookups; a multi-round search does not authorize spawning an agent.', [('pattern','string')]),
    'lsp.txt':('LSP',
        'Use the native LSP operation enum for definitions, references, hover, symbols, implementations and call hierarchy. Supply actual filePath, line and character fields; line/character are 1-based at this native tool boundary. Do not rename filePath to file_path here or send an upstream workspaceSymbol query field that the native schema does not accept. The host selects the configured server and translates to LSP wire positions. Missing server/process support is an error, not a successful empty answer. A diagnostic notification is server evidence, not proof that the current edit caused a bug.', [('operation','string'),('filePath','string'),('line','integer'),('character','integer')]),
    'question.txt':('AskUserQuestion',RULES['tool-description-askuserquestion'][2], [('questions','array')]),
    'task.txt':('Agent',AGENT+' Use native prompt and actual subagent_type/description fields. Native resume, when advertised, takes an actual resumable agent identifier; do not send upstream task_id as if it were a native field. Agent results and task records remain separate from authorization.', [('prompt','string')]),
    'webfetch.txt':('WebFetch',WEBFETCH+' The native call requires prompt; upstream format is not an accepted replacement for prompt and does not configure returned HTML/text modes.', [('url','string'),('prompt','string')]),
    'websearch.txt':('WebSearch',WEBSEARCH+' Do not send upstream crawling/type/context-length/result-count options absent from the advertised native schema. A query is not a promise that every target URL was crawled.', [('query','string')]),
    'skill.txt':('Skill',
        'Load only an actually available relevant native Skill using the advertised skill name and optional args. Inspect its returned workflow and resources under the current user task and host permissions. A source reference or tool name does not install a Skill, execute its scripts, authorize external messages or establish dependencies. Keep actual directory/loading scope and subsequent native tool checks; report an unavailable Skill instead of inventing its instructions.', [('skill','string')]),
    'todowrite.txt':('TodoWrite',
        'Maintain a useful current task checklist with the complete native todos array. Each item uses content, status and activeForm; accepted statuses are pending, in_progress and completed. Mark completion only after the actual task outcome is achieved and verified; a tool invocation ending does not complete the task. The native first-write guard rejects an all-completed initial list. Update stale plans without inventing work or losing current user requirements. TodoWrite is tracking, not a persistent goal, scheduling or permission protocol.', [('todos','array')]),
    'plan-enter.txt':('EnterPlanMode',
        'Request native plan mode when research and design before changes are appropriate to the current user request. Use the actual empty-object input and host permission flow; this does not switch to an upstream plan agent or spawn a worker. A planning request, tool invocation or written plan does not establish that the mode transition succeeded. Follow the real returned state and read-only restrictions; do not delay an already authorized straightforward action merely to manufacture approval.', []),
    'plan-exit.txt':('ExitPlanMode',
        'Present the concrete current plan through native ExitPlanMode and its actual plan/planFilePath/allowedPrompts schema when appropriate. Omit planFilePath so the host binds its session plan path; explicit unbound or different paths are rejected. An existing host file supplies the normalized snapshot. Check actual I/O outcomes and errors. Do not assume the upstream build-agent switch or a fixed plan-file location. A written plan, named allowed prompt or tool call is not user approval. Follow actual current task scope, native permission decisions and independently observed mode state.', []),
    'apply_patch.txt':('PromptProtocol',
        'For an upstream patch envelope, use native PromptProtocol with protocol="apply_patch" and payload.patch containing the complete Begin Patch/End Patch text. The host returns an advisory native plan; it does not edit files, dispatch tools or grant permission. The supported subset is Add/Update/Delete with exact anchors; Move/EOF extensions and atomic multi-file semantics are not established. Read real target files and validate current state before executing a proposed native Write/Edit/delete operation under actual permissions. Never report a conversion as an applied patch.', [('protocol','string'),('payload','object')]),
    'shell/shell.txt':('Shell',
        'Execute a requested terminal operation with the actual native command field and current shell syntax. Resolve paths against the actual runtime workspace and permissions; do not assume an upstream tmp directory is created or pre-approved. Prefer available dedicated file/search/edit tools when they cover the task, unless the user specifically requests shell work. Native timeout and output limits are distinct from upstream sessions, yield times, token budgets and PTY/stdin handles. Use run_in_background only if actually advertised, keep the real returned task ID, and verify terminal results; a launch or active wait timeout is not completion or a reason to duplicate the command. Follow actual quoting and authorization for commits, pushes, PRs, deletion and network actions. Do not infer a shell switch, gh installation, sandbox override or remote environment from this source.', [('command','string')]),
}


def adapt_opencode_tool(fragment):
    if not fragment['id'].startswith(PREFIX):
        return None
    path=fragment['id'][len(PREFIX):]
    if path not in TOOLS:
        return None
    target,text,fields=TOOLS[path]
    gates=['native_schema:'+target+':object']
    gates += ['native_schema:'+target+':'+field+':'+kind for field,kind in fields]
    aliases={}
    if target=='Shell':
        gates=['native_schema:command_execution']
        aliases={'Bash':'standard','PowerShell':'standard'}
    fragment.update(kind='tool',target=target,status='conditional',variant='standard',text=text,
        variables=[],original_variables=fragment['variables'],gates=gates,consumer_variants=aliases,
        excluded_segments=[{'text':fragment['text'],'reason':'Upstream opencode field names, runtime defaults, shell interpolation, tool/agent transitions and unsupported network/patch options are replaced by the verified native contract. Preserve raw source and hash; do not execute upstream templates.'}],
        reason='Opencode source intent adapted to actual PoemAI tool schema and lifecycle, including native aliases; source family remains generic.')
    fragment['rewrites'].append('opencode tool template -> explicit native field/schema and lifecycle contract; no upstream runtime or authorization inferred')
    return fragment
