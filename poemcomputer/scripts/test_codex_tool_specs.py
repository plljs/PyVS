import unittest
from codex_tool_specs import extract_specs, adapt_spec


class CodexToolSpecTests(unittest.TestCase):
    def test_forwarders_resolve_only_unaliased_root_import_calls(self):
        source = '''
        use crate::tools::handlers::shell_spec::{create_shell_tool, CommandToolOptions};
        use crate::tools::handlers::image_spec::create_image_tool as renamed_image_tool;
        #[cfg(test)] use crate::test_spec::create_test_tool;
        const SAMPLE: &str = r#"use crate::fake::create_fake_tool; create_fake_tool()"#;
        fn wrapper() -> ToolSpec {
            // create_fake_tool()
            create_shell_tool(CommandToolOptions {})
        }
        fn alias() -> ToolSpec { renamed_image_tool() }
        mod nested {
            use crate::tools::handlers::shell_spec::create_shell_tool;
            fn isolated() -> ToolSpec { create_shell_tool() }
        }
        '''
        rows = {row['factory']: row for row in extract_specs(source)}
        self.assertEqual(rows['wrapper']['module_scope'], 'root')
        self.assertEqual(rows['wrapper']['delegated_calls'], [{'name':'create_shell_tool','path':'crate::tools::handlers::shell_spec::create_shell_tool'}])
        self.assertEqual(rows['alias']['delegated_calls'], [])
        self.assertEqual(rows['isolated']['module_scope'], 'nested')
        self.assertEqual(rows['isolated']['delegated_calls'], [])
        self.assertIsNone(adapt_spec(rows['wrapper'])['target'])

    def test_factory_scopes_skip_cfg_helpers_and_test_module_fixtures(self):
        source = '''
        #[cfg(test)] pub fn wrapper() -> ToolSpec { create_runtime_tool() }
        pub fn create_runtime_tool() -> ToolSpec {
            ToolSpec::Function(ResponsesApiTool { name: "exec_command".to_string(),
                description: if windows { format!("Runs a command. {}", note()) } else { "Runs a command.".to_string() },
                parameters: schema(), strict:false })
        }
        #[cfg(test)] mod fixture {
            fn fake() -> ToolSpec { ResponsesApiTool { name:"tool_search", description:"Google Drive fixture" } }
        }
        '''
        rows = extract_specs(source)
        self.assertEqual([(row['factory'], row['tool']) for row in rows], [('create_runtime_tool', 'exec_command')])
        self.assertIn('if windows', rows[0]['description_expression'])
        self.assertNotIn('Google Drive', rows[0]['raw'])

    def test_raw_strings_nested_comments_chars_and_test_constants_do_not_poison_identity(self):
        source = '''
        const TOOL_NAME: &str = "sleep";
        #[cfg(test)] const TOOL_NAME: &str = "fake";
        /* nested /* { } */ comment */
        fn create_sleep_tool() -> ToolSpec {
            let bytes = br##"{"a":"} // quote"}"##;
            let brace = '{';
            ToolSpec::Function(ResponsesApiTool { name:TOOL_NAME.to_string(),description:r#"Wait {count}."#.to_string(),parameters:schema() })
        }
        #[cfg(test)] mod tests { const TOOL_NAME: &str = "not-runtime"; }
        '''
        rows = extract_specs(source)
        self.assertEqual(rows[0]['tool'], 'sleep')
        self.assertEqual(adapt_spec(rows[0])['target'], 'Sleep')
        self.assertEqual(adapt_spec(rows[0])['parameter_fields'], ['duration_ms'])

    def test_equal_tool_names_with_distinct_wait_protocols_are_not_file_aliases(self):
        completion = adapt_spec({'factory':'create_wait_agent_tool_v1', 'tool':'wait_agent'})
        mailbox = adapt_spec({'factory':'create_wait_agent_tool_v2', 'tool':'wait_agent'})
        self.assertEqual(completion['target'], 'WaitAgent')
        self.assertEqual(completion['parameter_fields'], ['agent_id','timeout_ms'])
        self.assertEqual(mailbox['kind'], 'scenario')
        self.assertEqual(mailbox['target'], 'agent_wait_scope')
        self.assertIn('does not implement', mailbox['text'])
        self.assertEqual(adapt_spec({'factory':'create_list_agents_tool','tool':'list_agents'})['target'],'ListAgents')
        for tool in ['interrupt_agent','close_agent','request_permissions']:
            self.assertIsNone(adapt_spec({'factory':'unrelated','tool':tool})['target'])
        observation=adapt_spec({'factory':'create_write_stdin_tool','tool':'write_stdin'})
        self.assertEqual(observation['target'],'PromptProtocol')
        self.assertIn('payload.native_task_id',observation['text'])
        self.assertIn('Nonempty stdin',observation['text'])
        for tool in ['list_mcp_resources','list_mcp_resource_templates']:
            mapped=adapt_spec({'factory':'resource_factory','tool':tool})
            self.assertEqual(mapped['target'],'ListMcpResourcesTool')
            self.assertEqual(mapped['parameter_fields'],['server'])
            self.assertIn('combined array',mapped['text'])
            self.assertIn('Do not pass an upstream cursor',mapped['text'])

    def test_native_shell_aliases_and_fields_do_not_translate_unrelated_quantities(self):
        converted = adapt_spec({'factory':'create_exec_command_tool_with_environment_id', 'tool':'exec_command'})
        self.assertEqual(converted['target'], 'Shell')
        self.assertEqual(set(converted['consumer_variants']), {'Bash','PowerShell'})
        self.assertEqual(converted['parameter_fields'], ['command'])
        self.assertIn('distinct from upstream yield_time_ms', converted['text'])
        self.assertIn('Do not assume a PTY', converted['text'])
        read=adapt_spec({'factory':'create_read_mcp_resource_tool','tool':'read_mcp_resource'})
        self.assertEqual(read['consumer_variants'],{'ReadMcpResourceTool':'standard'})
        self.assertEqual(read['gates'],['native_schema:mcp_resource_read'])
        context=adapt_spec({'factory':'create_get_context_remaining_tool','tool':'get_context_remaining'})
        self.assertEqual((context['kind'],context['target']),('scenario','context_audit'))
        self.assertEqual(context['gates'],['event:native_context_audit'])
        self.assertEqual(context['parameter_fields'],[])
        self.assertIn('exact provider tokens_left is unavailable',context['text'])

    def test_descriptions_record_real_helper_provenance_and_forwarders_stay_data(self):
        source = '''
        fn create_agent() -> ToolSpec { ResponsesApiTool { name:"spawn_agent", description:agent_description(options), parameters:schema() } }
        fn agent_description(options: Options) -> String { "Bounded task".to_string() }
        fn delegated() -> ToolSpec { create_agent() }
        '''
        rows=extract_specs(source)
        self.assertEqual(rows[0]['description_dependencies'][0]['function'],'agent_description')
        self.assertEqual(len(rows[0]['description_dependencies'][0]['sha256']),64)
        forwarded=rows[1]
        self.assertEqual(forwarded['scope_kind'],'forwarder_or_dynamic')
        self.assertIsNone(adapt_spec(forwarded)['target'])


if __name__ == '__main__':
    unittest.main()
