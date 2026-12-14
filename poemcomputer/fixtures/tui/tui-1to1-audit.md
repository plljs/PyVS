# TUI 1:1 Audit Evidence

This fixture is the machine-readable gate for the TUI 1:1 coverage pass.
It is derived from source paths, committed Rust fixtures, and materialized
legacy Ink/staticRender snapshots under `target/tui-legacy-snapshots`.

`xtask audit` verifies that every path exists. For captured gates that point at
`target/tui-legacy-snapshots`, `xtask audit` also verifies legacy render
provenance: `legacy_renderer`, `legacy_renderer_execution`,
`capture_kind: legacy_ink_render`, `legacy_static_render`,
`capture_body_format: fenced_ansi`, and an ANSI body.

Gate state semantics:
- `passed`: Rust fixture or local Rust behavior gate passed.
- `captured`: legacy Ink/staticRender evidence was captured and provenance-checked, but Rust-vs-legacy diff is not yet proven.
- `diff-passed`: Rust output was directly compared against legacy output and the normalized diff passed.
- `missing`/`blocked`/`manual`: not machine-proven.

UI: REPL
Legacy: D:/Desktop/PoemAI/PoemAI/src/screens/REPL.tsx
Rust: crates/poem-tui/src/screens/conversation.rs
Fixture: fixtures/tui/repl-runtime.snapshot.md
Status: legacy-snapshots-captured
Gaps: REPL Rust-vs-legacy normalized diff evidence now covers streaming transition, keyboard flow, palette, and wrapping probes; live terminal/full query-loop E2E is still required for runtime integration parity.
MachineGates: gate.layout_marker=passed, gate.streaming_state_fixture=diff-passed, gate.keyboard_flow_fixture=diff-passed, gate.color_palette_snapshot=diff-passed, gate.ink_wrapping_snapshot=diff-passed
GateEvidence: gate.layout_marker->fixtures/tui/repl-runtime.snapshot.md; gate.streaming_state_fixture->target/tui-parity-diff/REPL/streaming-state.diff.md; gate.keyboard_flow_fixture->target/tui-parity-diff/REPL/keyboard-flow.diff.md; gate.color_palette_snapshot->target/tui-parity-diff/REPL/color-palette.diff.md; gate.ink_wrapping_snapshot->target/tui-parity-diff/REPL/ink-wrapping.diff.md
GateBlockers:
GateCapture: gate.streaming_state_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=REPL:gate.streaming_state_fixture; gate.keyboard_flow_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=REPL:gate.keyboard_flow_fixture; gate.color_palette_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=REPL:gate.color_palette_snapshot; gate.ink_wrapping_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=REPL:gate.ink_wrapping_snapshot
EvidenceKinds: layout->rust-snapshot:fixtures/tui/repl-runtime.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/REPL/ink-wrapping.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/repl-runtime.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/REPL/color-palette.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/REPL/keyboard-flow.legacy.snapshot.md

UI: PromptInput
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/PromptInput/PromptInput.tsx
Rust: crates/poem-tui/src/prompt_input.rs
Fixture: fixtures/tui/prompt-input.snapshot.md
Status: legacy-snapshots-captured
Gaps: PromptInput Rust-vs-legacy normalized diff evidence now covers completion, queued commands, footer hint, paste/image rendering, and vim mode; live terminal editing and file picker interaction still require broader TUI E2E.
MachineGates: gate.basic_input_marker=passed, gate.completion_fixture=diff-passed, gate.queued_command_fixture=diff-passed, gate.footer_hint_fixture=diff-passed, gate.paste_image_fixture=diff-passed, gate.vim_mode_fixture=diff-passed
GateEvidence: gate.basic_input_marker->fixtures/tui/prompt-input.snapshot.md; gate.completion_fixture->target/tui-parity-diff/PromptInput/completion.diff.md; gate.queued_command_fixture->target/tui-parity-diff/PromptInput/queued-command.diff.md; gate.footer_hint_fixture->target/tui-parity-diff/PromptInput/footer-hint.diff.md; gate.paste_image_fixture->target/tui-parity-diff/PromptInput/paste-image.diff.md; gate.vim_mode_fixture->target/tui-parity-diff/PromptInput/vim-mode.diff.md
GateBlockers:
GateCapture: gate.completion_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=PromptInput:gate.completion_fixture; gate.paste_image_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=PromptInput:gate.paste_image_fixture
EvidenceKinds: layout->rust-snapshot:target/tui-rust-snapshots/PromptInput/footer-hint.rust.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PromptInput/footer-hint.legacy.snapshot.md; copy->rust-snapshot:target/tui-rust-snapshots/PromptInput/queued-command.rust.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PromptInput/queued-command.legacy.snapshot.md; colors->rust-snapshot:target/tui-rust-snapshots/PromptInput/footer-hint.rust.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PromptInput/footer-hint.legacy.snapshot.md; keybindings->rust-snapshot:target/tui-rust-snapshots/PromptInput/vim-mode.rust.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PromptInput/vim-mode.legacy.snapshot.md

UI: PermissionDialog
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/permissions/PermissionDialog.tsx
Rust: crates/poem-tui/src/permission_ui.rs
Fixture: fixtures/tui/permission-dialog.snapshot.md
Status: legacy-snapshots-captured
Gaps: PermissionDialog Rust-vs-legacy normalized diff evidence now covers tool variants, rule editing, debug details, sandbox wording, and shortcuts; permission handler side effects and broader workflow E2E remain external gates.
MachineGates: gate.dialog_marker=passed, gate.per_tool_variant_fixtures=diff-passed, gate.rule_editing_fixture=diff-passed, gate.debug_info_fixture=diff-passed, gate.sandbox_wording_snapshot=diff-passed, gate.shortcut_snapshot=diff-passed
GateEvidence: gate.dialog_marker->fixtures/tui/permission-dialog.snapshot.md; gate.per_tool_variant_fixtures->target/tui-parity-diff/PermissionDialog/per-tool-variants.diff.md; gate.rule_editing_fixture->target/tui-parity-diff/PermissionDialog/rule-editing.diff.md; gate.debug_info_fixture->target/tui-parity-diff/PermissionDialog/debug-info.diff.md; gate.sandbox_wording_snapshot->target/tui-parity-diff/PermissionDialog/sandbox-wording.diff.md; gate.shortcut_snapshot->target/tui-parity-diff/PermissionDialog/shortcuts.diff.md
GateBlockers:
GateCapture: gate.per_tool_variant_fixtures->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=PermissionDialog:gate.per_tool_variant_fixtures; gate.rule_editing_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=PermissionDialog:gate.rule_editing_fixture; gate.sandbox_wording_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=PermissionDialog:gate.sandbox_wording_snapshot
EvidenceKinds: layout->rust-snapshot:fixtures/tui/permission-dialog.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PermissionDialog/shortcuts.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/permission-dialog.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PermissionDialog/sandbox-wording.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/PermissionDialog/per-tool-variants.legacy.snapshot.md; keybindings->rust-snapshot:target/tui-rust-snapshots/PermissionDialog/shortcuts.rust.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/PermissionDialog/shortcuts.legacy.snapshot.md

UI: MessageList
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/Messages.tsx
Rust: crates/poem-tui/src/messages.rs
Fixture: fixtures/tui/message-list.snapshot.md
Status: legacy-snapshots-captured
Gaps: MessageList Rust-vs-legacy normalized diff evidence now covers timestamps, redacted thinking, markdown wrapping, virtual-list boundaries, and grouped tool rendering; live scroll/input integration and ANSI byte-for-byte styling still require broader TUI E2E.
MachineGates: gate.message_marker=passed, gate.virtual_list_fixture=diff-passed, gate.grouped_tool_rendering_fixture=diff-passed, gate.timestamp_snapshot=diff-passed, gate.redacted_thinking_snapshot=diff-passed, gate.markdown_wrapping_snapshot=diff-passed
GateEvidence: gate.message_marker->fixtures/tui/message-list.snapshot.md; gate.virtual_list_fixture->target/tui-parity-diff/MessageList/virtual-list.diff.md; gate.grouped_tool_rendering_fixture->target/tui-parity-diff/MessageList/grouped-tool-rendering.diff.md; gate.timestamp_snapshot->target/tui-parity-diff/MessageList/timestamp.diff.md; gate.redacted_thinking_snapshot->target/tui-parity-diff/MessageList/redacted-thinking.diff.md; gate.markdown_wrapping_snapshot->target/tui-parity-diff/MessageList/markdown-wrapping.diff.md
GateBlockers:
GateCapture: gate.virtual_list_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MessageList:gate.virtual_list_fixture; gate.grouped_tool_rendering_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MessageList:gate.grouped_tool_rendering_fixture; gate.timestamp_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MessageList:gate.timestamp_snapshot; gate.redacted_thinking_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MessageList:gate.redacted_thinking_snapshot; gate.markdown_wrapping_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MessageList:gate.markdown_wrapping_snapshot
EvidenceKinds: layout->rust-snapshot:fixtures/tui/message-list.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/MessageList/virtual-list.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/message-list.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/MessageList/timestamp.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/MessageList/grouped-tool-rendering.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/MessageList/virtual-list.legacy.snapshot.md

UI: Diff
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/StructuredDiff.tsx
Rust: crates/poem-tui/src/diff.rs
Fixture: fixtures/tui/diff.snapshot.md
Status: legacy-snapshots-captured
Gaps: Diff Rust-vs-legacy normalized diff evidence now covers file lists, hunk controls, IDE prompts, split sizing, and syntax color probes; broader interactive IDE workflows still rely on external E2E.
MachineGates: gate.diff_marker=passed, gate.file_list_fixture=diff-passed, gate.hunk_control_fixture=diff-passed, gate.ide_prompt_fixture=diff-passed, gate.side_by_side_sizing_snapshot=diff-passed, gate.syntax_color_snapshot=diff-passed
GateEvidence: gate.diff_marker->fixtures/tui/diff.snapshot.md; gate.file_list_fixture->target/tui-parity-diff/Diff/file-list.diff.md; gate.hunk_control_fixture->target/tui-parity-diff/Diff/hunk-controls.diff.md; gate.ide_prompt_fixture->target/tui-parity-diff/Diff/ide-prompt.diff.md; gate.side_by_side_sizing_snapshot->target/tui-parity-diff/Diff/side-by-side-sizing.diff.md; gate.syntax_color_snapshot->target/tui-parity-diff/Diff/syntax-color.diff.md
GateBlockers:
GateCapture: gate.file_list_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Diff:gate.file_list_fixture; gate.hunk_control_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Diff:gate.hunk_control_fixture; gate.ide_prompt_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Diff:gate.ide_prompt_fixture; gate.side_by_side_sizing_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Diff:gate.side_by_side_sizing_snapshot; gate.syntax_color_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Diff:gate.syntax_color_snapshot
EvidenceKinds: layout->rust-snapshot:fixtures/tui/diff.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/Diff/side-by-side-sizing.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/diff.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/Diff/file-list.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/Diff/syntax-color.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/Diff/hunk-controls.legacy.snapshot.md

UI: Settings
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/ManagedSettingsSecurityDialog/ManagedSettingsSecurityDialog.tsx
Rust: crates/poem-tui/src/screens/settings.rs
Fixture: fixtures/tui/settings.snapshot.md
Status: legacy-snapshots-captured
Gaps: Settings Rust-vs-legacy normalized diff evidence now covers managed security, full catalog, validation errors, and save/cancel flow; interactive settings navigation and persistence still require broader E2E.
MachineGates: gate.settings_marker=passed, gate.managed_security_dialog_fixture=diff-passed, gate.full_catalog_fixture=diff-passed, gate.validation_error_fixture=diff-passed, gate.save_cancel_flow_fixture=diff-passed
GateEvidence: gate.settings_marker->fixtures/tui/settings.snapshot.md; gate.managed_security_dialog_fixture->target/tui-parity-diff/Settings/managed-security-dialog.diff.md; gate.full_catalog_fixture->target/tui-parity-diff/Settings/full-catalog.diff.md; gate.validation_error_fixture->target/tui-parity-diff/Settings/validation-error.diff.md; gate.save_cancel_flow_fixture->target/tui-parity-diff/Settings/save-cancel-flow.diff.md
GateBlockers:
GateCapture: gate.managed_security_dialog_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Settings:gate.managed_security_dialog_fixture; gate.full_catalog_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Settings:gate.full_catalog_fixture; gate.validation_error_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Settings:gate.validation_error_fixture; gate.save_cancel_flow_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Settings:gate.save_cancel_flow_fixture
EvidenceKinds: layout->rust-snapshot:fixtures/tui/settings.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/Settings/full-catalog.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/settings.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/Settings/validation-error.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/Settings/managed-security-dialog.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/Settings/save-cancel-flow.legacy.snapshot.md

UI: MCP
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/mcp/MCPSettings.tsx
Rust: crates/poem-tui/src/mcp.rs
Fixture: fixtures/tui/mcp.snapshot.md
Status: legacy-snapshots-captured
Gaps: MCP stable snapshots for stdio, remote, agent menus, reconnect state, import dialog, and approval flow are covered by Rust-vs-legacy normalized diff evidence; live MCP process transport/auth reconnection still require broader integration E2E.
MachineGates: gate.mcp_marker=passed, gate.stdio_server_menu_fixture=diff-passed, gate.remote_server_menu_fixture=diff-passed, gate.agent_server_menu_fixture=diff-passed, gate.reconnect_state_fixture=diff-passed, gate.import_dialog_fixture=diff-passed, gate.approval_flow_fixture=diff-passed
GateEvidence: gate.mcp_marker->fixtures/tui/mcp.snapshot.md; gate.stdio_server_menu_fixture->target/tui-parity-diff/MCP/stdio-server-menu.diff.md; gate.remote_server_menu_fixture->target/tui-parity-diff/MCP/remote-server-menu.diff.md; gate.agent_server_menu_fixture->target/tui-parity-diff/MCP/agent-server-menu.diff.md; gate.reconnect_state_fixture->target/tui-parity-diff/MCP/reconnect-state.diff.md; gate.import_dialog_fixture->target/tui-parity-diff/MCP/import-dialog.diff.md; gate.approval_flow_fixture->target/tui-parity-diff/MCP/approval-flow.diff.md
GateBlockers:
GateCapture: gate.stdio_server_menu_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MCP:gate.stdio_server_menu_fixture; gate.remote_server_menu_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MCP:gate.remote_server_menu_fixture; gate.agent_server_menu_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MCP:gate.agent_server_menu_fixture; gate.reconnect_state_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MCP:gate.reconnect_state_fixture; gate.import_dialog_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MCP:gate.import_dialog_fixture; gate.approval_flow_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=MCP:gate.approval_flow_fixture
EvidenceKinds: layout->rust-snapshot:fixtures/tui/mcp.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/MCP/stdio-server-menu.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/mcp.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/MCP/remote-server-menu.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/MCP/approval-flow.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/MCP/agent-server-menu.legacy.snapshot.md

UI: Task
Legacy: D:/Desktop/PoemAI/PoemAI/src/components/TaskListV2.tsx
Rust: crates/poem-tui/src/tasks_v2.rs
Fixture: fixtures/tui/task.snapshot.md
Status: legacy-snapshots-captured
Gaps: Task stable snapshots for resume, background footer, agent team status, shutdown, and error states are covered by Rust-vs-legacy normalized diff evidence; broader interactive task resume/stop workflows still require external E2E.
MachineGates: gate.task_marker=passed, gate.resume_task_fixture=diff-passed, gate.background_footer_fixture=diff-passed, gate.agent_team_status_fixture=diff-passed, gate.shutdown_state_fixture=diff-passed, gate.error_state_fixture=diff-passed
GateEvidence: gate.task_marker->fixtures/tui/task.snapshot.md; gate.resume_task_fixture->target/tui-parity-diff/Task/resume-task.diff.md; gate.background_footer_fixture->target/tui-parity-diff/Task/background-footer.diff.md; gate.agent_team_status_fixture->target/tui-parity-diff/Task/agent-team-status.diff.md; gate.shutdown_state_fixture->target/tui-parity-diff/Task/shutdown-state.diff.md; gate.error_state_fixture->target/tui-parity-diff/Task/error-state.diff.md
GateBlockers:
GateCapture: gate.resume_task_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Task:gate.resume_task_fixture; gate.background_footer_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Task:gate.background_footer_fixture; gate.agent_team_status_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Task:gate.agent_team_status_fixture; gate.shutdown_state_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Task:gate.shutdown_state_fixture; gate.error_state_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=Task:gate.error_state_fixture
EvidenceKinds: layout->rust-snapshot:fixtures/tui/task.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/Task/resume-task.legacy.snapshot.md; copy->rust-snapshot:fixtures/tui/task.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/Task/error-state.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/Task/agent-team-status.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/Task/background-footer.legacy.snapshot.md

UI: AskUserQuestion
Legacy: D:/Desktop/PoemAI/PoemAI/src/tools/AskUserQuestionTool/AskUserQuestionTool.tsx
Rust: crates/poem-tui/src/ask_user_question.rs
Fixture: target/tui-legacy-snapshots/AskUserQuestion/result-message.legacy.snapshot.md
Status: legacy-snapshots-captured
Gaps: Legacy AskUserQuestion result-message snapshot is captured; Rust-vs-legacy normalized diff evidence now exists in target/tui-parity-diff/AskUserQuestion/result-message.diff.md, while interactive question collection still requires broader runtime/UI collector evidence.
MachineGates: gate.result_message_snapshot=diff-passed
GateEvidence: gate.result_message_snapshot->target/tui-parity-diff/AskUserQuestion/result-message.diff.md
GateBlockers:
GateCapture: gate.result_message_snapshot->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=AskUserQuestion:gate.result_message_snapshot
EvidenceKinds: copy->rust-snapshot:fixtures/tui/ask-user-question.snapshot.md legacy-snapshot:target/tui-legacy-snapshots/AskUserQuestion/result-message.legacy.snapshot.md
