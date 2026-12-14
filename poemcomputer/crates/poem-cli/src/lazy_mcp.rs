//! On-demand adapter. Construction, tool registration and status inspection never spawn a host.
use crate::CliContext;
use poem_mcp::{
    McpError, McpPrompt, McpProvider, McpRequestControl, McpResource, McpTool, ResourceContent,
    ResourceTemplate, ToolCallResult,
};
use std::sync::Arc;

pub struct LazyMcpProvider {
    context: CliContext,
    name: String,
    epoch: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_controlled_reads_and_notifications_do_not_start_lazy_provider() {
        let root = tempfile::tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.path());
        context.runtime_config.project.mcp_servers.insert(
            "cancelled-lazy".into(),
            poem_config::McpServerConfig {
                command: Some("must-not-start-cancelled".into()),
                transport: Some("stdio".into()),
                ..Default::default()
            },
        );
        let lazy = LazyMcpProvider::new(&context, "cancelled-lazy".into());
        let token = poem_mcp::McpCancellationToken::new();
        token.cancel();
        let control = McpRequestControl::new(token);
        assert!(matches!(
            lazy.call_tool_with_control("tool", "{}", &control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.list_resources_with_control(&control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.list_tools_metadata_with_control(&control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.list_resource_templates_with_control(&control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.list_prompts_metadata_with_control(&control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.read_resource_contents_with_control("uri", &control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.get_prompt_with_arguments_with_control("p", &Default::default(), &control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.get_prompt_result_with_control("p", &Default::default(), &control),
            Err(McpError::Cancelled)
        ));
        assert!(matches!(
            lazy.send_notification_with_control(
                "notifications/test",
                serde_json::json!({}),
                &control
            ),
            Err(McpError::Cancelled)
        ));
        let controller = context.mcp_runtime.lock().unwrap();
        assert!(controller.active_provider_leases().is_empty());
        assert!(controller.diagnostics().is_empty());
    }
    #[test]
    fn cached_skill_authority_inspection_does_not_start_mcp() {
        let root = tempfile::tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.path());
        context.runtime_config.project.mcp_servers.insert(
            "passive-skill".into(),
            poem_config::McpServerConfig {
                command: Some("must-not-start-for-authority-check".into()),
                transport: Some("stdio".into()),
                ..Default::default()
            },
        );
        let lazy = LazyMcpProvider::new(&context, "passive-skill".into());
        assert!(lazy.cached_content_authority().unwrap().is_none());
        let controller = context.mcp_runtime.lock().unwrap();
        assert!(controller.active_provider_leases().is_empty());
        assert!(controller.diagnostics().is_empty());
    }
}
impl LazyMcpProvider {
    pub fn new(context: &CliContext, name: String) -> Self {
        Self {
            context: context.clone(),
            epoch: context
                .mcp_runtime
                .lock()
                .map(|mut controller| controller.capture_server_epoch(&name))
                .unwrap_or(u64::MAX),
            name,
        }
    }
    fn provider(&self) -> Result<Arc<dyn McpProvider>, McpError> {
        self.provider_with_control(&McpRequestControl::default())
    }
    fn provider_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Arc<dyn McpProvider>, McpError> {
        control.check()?;
        crate::mcp_runtime_controller::McpRuntimeController::ensure_shared_provider(
            &self.context.mcp_runtime,
            &self.context,
            &self.name,
            self.epoch,
            control,
        )
    }
}
impl McpProvider for LazyMcpProvider {
    fn cached_content_authority(&self) -> Result<Option<String>, McpError> {
        let provider = self.context.mcp_runtime.lock().ok().and_then(|controller| {
            if controller.server_epoch(&self.name) != self.epoch {
                return None;
            }
            controller.active_provider_leases().remove(&self.name)
        });
        // Authority inspection must never call provider(), which could start a host.
        match provider {
            Some(provider) => provider.cached_content_authority(),
            None => Ok(None),
        }
    }
    fn routing_catalog(&self) -> poem_mcp::McpRoutingCatalog {
        let provider = self.context.mcp_runtime.lock().ok().and_then(|controller| {
            if controller.server_epoch(&self.name) != self.epoch {
                return None;
            }
            controller.active_provider_leases().remove(&self.name)
        });
        provider
            .map(|provider| provider.routing_catalog())
            .unwrap_or_default()
    }

    fn ensure_ready_with_control(&self, control: &McpRequestControl) -> Result<(), McpError> {
        self.provider_with_control(control).map(|_| ())
    }
    fn call_tool(&self, name: &str, input: &str) -> Result<String, McpError> {
        self.provider()?.call_tool(name, input)
    }
    fn call_tool_with_control(
        &self,
        name: &str,
        input: &str,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.call_tool_with_control(name, input, control)
    }
    fn call_tool_result_with_control(
        &self,
        name: &str,
        input: &str,
        control: &McpRequestControl,
    ) -> Result<ToolCallResult, McpError> {
        control.check()?;
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.call_tool_result_with_control(name, input, control)
    }
    fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
        self.provider()?.list_tools_metadata()
    }
    fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        self.provider()?.list_resources()
    }
    fn list_resource_templates(&self) -> Result<Vec<ResourceTemplate>, McpError> {
        self.provider()?.list_resource_templates()
    }
    fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        self.provider()?.read_resource(uri)
    }
    fn read_resource_contents(&self, uri: &str) -> Result<Vec<ResourceContent>, McpError> {
        self.provider()?.read_resource_contents(uri)
    }
    fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
        self.provider()?.list_prompts_metadata()
    }
    fn get_prompt(&self, name: &str) -> Result<String, McpError> {
        self.provider()?.get_prompt(name)
    }
    fn get_prompt_with_arguments(
        &self,
        name: &str,
        args: &std::collections::HashMap<String, String>,
    ) -> Result<String, McpError> {
        self.provider()?.get_prompt_with_arguments(name, args)
    }
    fn list_resources_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpResource>, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.list_resources_with_control(control)
    }
    fn list_tools_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpTool>, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.list_tools_metadata_with_control(control)
    }
    fn list_resource_templates_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceTemplate>, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.list_resource_templates_with_control(control)
    }
    fn list_prompts_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpPrompt>, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.list_prompts_metadata_with_control(control)
    }
    fn read_resource_contents_with_control(
        &self,
        uri: &str,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceContent>, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.read_resource_contents_with_control(uri, control)
    }
    fn get_prompt_with_arguments_with_control(
        &self,
        name: &str,
        args: &std::collections::HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.get_prompt_with_arguments_with_control(name, args, control)
    }
    fn get_prompt_result_with_control(
        &self,
        name: &str,
        args: &std::collections::HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<serde_json::Value, McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.get_prompt_result_with_control(name, args, control)
    }
    fn send_notification_with_control(
        &self,
        method: &str,
        params: serde_json::Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let provider = self.provider_with_control(control)?;
        control.check()?;
        provider.send_notification_with_control(method, params, control)
    }
    fn server_name(&self) -> Option<&str> {
        Some(&self.name)
    }
}
