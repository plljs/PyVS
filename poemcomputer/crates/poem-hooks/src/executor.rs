//! 钩子执行器。
//!
//! 本模块提供钩子的异步执行功能，支持超时和取消。
//! 对齐 TS `utils/hooks/execHttpHook.ts`、`execAgentHook.ts`、`execPromptHook.ts`。

use crate::ssrf_guard::check_http_target;
use crate::types::{
    HookConfig, HookEvent, HookEventType, HookExecType, HookOutcome, HookPermissionBehavior,
    HookResult,
};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

/// Unix 上把 hook 命令放进独立进程组，并在作用域结束时终止整棵进程树。
///
/// 超时或取消时 `tokio::time::timeout` 只会丢弃 future；如果没有这个守卫，
/// `sh -c` 启动的孙进程会继续存活。
#[cfg(unix)]
struct HookProcessGroupGuard {
    process_group_id: i32,
}

#[cfg(unix)]
impl HookProcessGroupGuard {
    fn new(pid: Option<u32>) -> Option<Self> {
        pid.map(|pid| Self {
            process_group_id: pid as i32,
        })
    }
}

#[cfg(unix)]
impl Drop for HookProcessGroupGuard {
    fn drop(&mut self) {
        if self.process_group_id <= 0 {
            return;
        }
        // 直接 SIGKILL：Drop 可能运行在 tokio worker 上，不能阻塞等待。
        // 先探测进程组是否仍存在，避免 PID 复用时误伤无关进程组。
        unsafe {
            let target = -self.process_group_id;
            if libc::kill(target, 0) == 0 {
                let _ = libc::kill(target, libc::SIGKILL);
            }
        }
    }
}

/// Agent/Prompt hook 的结构化响应。
///
/// 对齐 TS `hookResponseSchema()`：`ok=true` 表示条件满足；`ok=false` 必须携带
/// 可展示给用户的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredHookResponse {
    /// hook 条件是否满足。
    pub ok: bool,
    /// 条件不满足时的原因。
    pub reason: Option<String>,
}

impl StructuredHookResponse {
    /// 构造成功响应。
    pub fn ok() -> Self {
        Self {
            ok: true,
            reason: None,
        }
    }

    /// 构造失败响应。
    pub fn not_met(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            reason: Some(reason.into()),
        }
    }
}

/// Agent/Prompt hook runtime。
///
/// TS 版本直接调用 query loop 或 model API；Rust 迁移中由宿主注入该 trait，以避免
/// executor 在缺少模型/query runtime 时伪造执行成功。
pub trait HookRuntime {
    /// 执行 agent hook，并返回结构化结果。
    fn execute_agent_hook<'a>(
        &'a mut self,
        hook: &HookConfig,
        event: &HookEvent,
        processed_prompt: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<StructuredHookResponse, String>> + Send + 'a>>;

    /// 执行 prompt hook，并返回结构化结果。
    fn execute_prompt_hook<'a>(
        &'a mut self,
        hook: &HookConfig,
        event: &HookEvent,
        processed_prompt: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<StructuredHookResponse, String>> + Send + 'a>>;
}

/// 钩子执行器。
#[derive(Debug)]
pub struct HookExecutor {
    /// 默认超时时间（秒）。
    default_timeout_secs: u64,
    workspace: Option<std::path::PathBuf>,
    process_settings: Option<std::sync::Arc<dyn poem_shell::executor::LiveSandboxSettings>>,
    /// HTTP 钩子允许访问的主机（域名或 IP 字面量）。默认为空，即拒绝内网/环回等地址。
    http_allowlist: Vec<String>,
}

impl HookExecutor {
    /// 创建钩子执行器。
    pub fn new(default_timeout_secs: u64) -> Self {
        Self {
            default_timeout_secs,
            workspace: std::env::current_dir().ok(),
            process_settings: None,
            http_allowlist: Vec::new(),
        }
    }

    pub fn with_workspace(mut self, workspace: std::path::PathBuf) -> Self {
        self.workspace = Some(workspace);
        self
    }

    /// 设置 HTTP 钩子的主机允许列表，例如 `["127.0.0.1", "hooks.internal.example"]`。
    /// 列表中的主机跳过 SSRF 地址检查。
    pub fn with_http_allowlist(mut self, allowlist: Vec<String>) -> Self {
        self.http_allowlist = allowlist;
        self
    }

    pub fn with_process_settings(
        mut self,
        settings: std::sync::Arc<dyn poem_shell::executor::LiveSandboxSettings>,
    ) -> Self {
        self.process_settings = Some(settings);
        self
    }

    /// 获取默认超时时间。
    pub fn default_timeout(&self) -> u64 {
        self.default_timeout_secs
    }

    /// 执行钩子（异步）。
    ///
    /// 对齐 TS 钩子执行逻辑：
    /// - 禁用的钩子直接返回允许
    /// - 命令执行：exit code 2 = 阻止
    /// - HTTP 执行：POST JSON，2xx = 允许
    /// - Agent/Prompt：当前 Rust 尚无对应运行时，失败关闭而不是伪装允许
    pub async fn execute(&self, hook: &HookConfig, event: &HookEvent) -> HookResult {
        self.execute_with_runtime(hook, event, None).await
    }

    /// 使用可选 Agent/Prompt runtime 执行钩子。
    ///
    /// Command/HTTP hook 不需要 runtime；Agent/Prompt hook 如果没有 runtime 会失败关闭，
    /// 有 runtime 时会按 TS `{ok, reason}` 结构化响应映射为成功或阻断。
    pub async fn execute_with_runtime(
        &self,
        hook: &HookConfig,
        event: &HookEvent,
        mut runtime: Option<&mut dyn HookRuntime>,
    ) -> HookResult {
        if !hook.enabled {
            return HookResult::allow();
        }

        let timeout = Duration::from_secs(hook.timeout_secs.max(1));

        let result = match hook.exec_type {
            HookExecType::Command => {
                tokio::time::timeout(timeout, self.execute_command(hook, event)).await
            }
            HookExecType::Http => {
                tokio::time::timeout(timeout, self.execute_http(hook, event)).await
            }
            HookExecType::Agent => {
                tokio::time::timeout(timeout, self.execute_agent(hook, event, runtime.take())).await
            }
            HookExecType::Prompt => {
                tokio::time::timeout(timeout, self.execute_prompt(hook, event, runtime.take()))
                    .await
            }
        };

        match result {
            Ok(result) => result,
            Err(_) => HookResult::block(format!(
                "Hook '{}' timed out after {}s",
                hook.name, hook.timeout_secs
            )),
        }
    }

    /// 从成功的命令 stdout 或 HTTP body 解析 TS 同步 hook JSON 输出。
    ///
    /// 如果输出不是 JSON，则保持旧的普通文本成功语义；如果是异步 hook JSON，
    /// 当前 Rust 尚无 AsyncHookRegistry，因此失败关闭。
    fn result_from_success_output(
        output_text: String,
        command: &str,
        expected_event_type: &HookEventType,
    ) -> HookResult {
        let trimmed = output_text.trim();
        if !trimmed.starts_with('{') {
            let mut result = HookResult::allow();
            result.message = Some(output_text);
            return result;
        }

        match Self::parse_sync_hook_json_output(trimmed, command, expected_event_type) {
            Ok(result) => result,
            Err(error) => HookResult::block(error),
        }
    }

    /// 将 hook 输入 JSON 注入 prompt。
    ///
    /// 对齐 TS `addArgumentsToPrompt()` 的核心行为：替换 `$ARGUMENTS`、`$ARGUMENTS[n]`
    /// 和 `$n`；如果没有占位符且输入非空，则追加 `ARGUMENTS: ...`。
    pub fn add_arguments_to_prompt(prompt: &str, json_input: &str) -> String {
        let original = prompt.to_string();
        let parsed_args = parse_prompt_arguments(json_input);
        let mut output = prompt.to_string();

        output = replace_indexed_arguments(&output, "$ARGUMENTS[", &parsed_args);
        output = replace_shorthand_arguments(&output, &parsed_args);
        output = output.replace("$ARGUMENTS", json_input);

        if output == original && !json_input.is_empty() {
            output.push_str("\n\nARGUMENTS: ");
            output.push_str(json_input);
        }
        output
    }

    /// 将结构化 hook 响应映射为执行结果。
    fn result_from_structured_hook_response(
        hook: &HookConfig,
        response: StructuredHookResponse,
        kind: &str,
    ) -> HookResult {
        if response.ok {
            return HookResult::allow();
        }

        let reason = response
            .reason
            .filter(|reason| !reason.trim().is_empty())
            .unwrap_or_else(|| "condition was not met".to_string());
        let mut result = HookResult::block(format!("{kind} hook condition was not met: {reason}"));
        if hook.event_type == HookEventType::Stop || hook.event_type == HookEventType::SubagentStop
        {
            result.prevent_continuation = true;
            result.stop_reason = Some(reason);
        }
        result
    }

    /// 解析 TS `SyncHookJSONOutput` 的核心字段。
    fn parse_sync_hook_json_output(
        json_output: &str,
        command: &str,
        expected_event_type: &HookEventType,
    ) -> Result<HookResult, String> {
        let value: Value = serde_json::from_str(json_output)
            .map_err(|error| format!("invalid hook JSON output: {error}"))?;

        if value
            .get("async")
            .and_then(Value::as_bool)
            .is_some_and(|enabled| enabled)
        {
            return Err("async hook output requires hook runtime registry".to_string());
        }

        let mut result = HookResult::allow();

        if value
            .get("continue")
            .and_then(Value::as_bool)
            .is_some_and(|should_continue| !should_continue)
        {
            result.prevent_continuation = true;
            result.stop_reason = value
                .get("stopReason")
                .and_then(Value::as_str)
                .map(str::to_string);
        }

        if let Some(system_message) = value.get("systemMessage").and_then(Value::as_str) {
            result.message = Some(system_message.to_string());
        }

        if let Some(decision) = value.get("decision").and_then(Value::as_str) {
            match decision {
                "approve" => {
                    result.permission_behavior = Some(HookPermissionBehavior::Allow);
                }
                "block" => {
                    let reason = value
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("Blocked by hook")
                        .to_string();
                    result.allow = false;
                    result.message = Some(reason.clone());
                    result.permission_behavior = Some(HookPermissionBehavior::Deny);
                    result.permission_decision_reason = Some(reason);
                }
                _ => return Err(format!("unknown hook decision: {decision}")),
            }
        }

        if let Some(specific) = value.get("hookSpecificOutput") {
            Self::apply_hook_specific_output(&mut result, specific, command, expected_event_type)?;
        }

        Ok(result)
    }

    /// 应用 hookSpecificOutput 字段。
    fn apply_hook_specific_output(
        result: &mut HookResult,
        specific: &Value,
        command: &str,
        expected_event_type: &HookEventType,
    ) -> Result<(), String> {
        let Some(event_name) = specific.get("hookEventName").and_then(Value::as_str) else {
            return Err("hookSpecificOutput.hookEventName is required".to_string());
        };

        if expected_event_type.as_str() != event_name {
            return Err(format!(
                "hookSpecificOutput event {event_name} does not match expected event {}",
                expected_event_type.as_str()
            ));
        }

        if let Some(additional_context) = specific.get("additionalContext").and_then(Value::as_str)
        {
            result
                .additional_contexts
                .push(additional_context.to_string());
        }

        match event_name {
            "PreToolUse" => {
                if let Some(permission) = specific.get("permissionDecision").and_then(Value::as_str)
                {
                    result.permission_behavior = Some(Self::parse_permission_behavior(permission)?);
                    if result.permission_behavior == Some(HookPermissionBehavior::Deny) {
                        let reason = specific
                            .get("permissionDecisionReason")
                            .and_then(Value::as_str)
                            .unwrap_or("Blocked by hook")
                            .to_string();
                        result.allow = false;
                        result.message = Some(format!("{reason}: {command}"));
                        result.permission_decision_reason = Some(reason);
                    }
                }
                if let Some(reason) = specific
                    .get("permissionDecisionReason")
                    .and_then(Value::as_str)
                {
                    result.permission_decision_reason = Some(reason.to_string());
                }
                if let Some(updated_input) = specific.get("updatedInput") {
                    result.modified_input = Some(updated_input.clone());
                }
            }
            "PostToolUse" => {
                if let Some(updated_output) = specific.get("updatedMCPToolOutput") {
                    result.updated_mcp_tool_output = Some(updated_output.clone());
                    result.output = Some(updated_output.clone());
                }
            }
            "PostToolUseFailure" => {}
            _ => {}
        }

        Ok(())
    }

    /// 解析 TS permissionDecision 字段。
    fn parse_permission_behavior(value: &str) -> Result<HookPermissionBehavior, String> {
        match value {
            "allow" => Ok(HookPermissionBehavior::Allow),
            "deny" => Ok(HookPermissionBehavior::Deny),
            "ask" => Ok(HookPermissionBehavior::Ask),
            "passthrough" => Ok(HookPermissionBehavior::Passthrough),
            _ => Err(format!("unknown hook permission behavior: {value}")),
        }
    }

    /// 执行命令钩子。
    ///
    /// 对齐 TS PreToolUse 语义：exit code 2 = 阻止操作。
    async fn execute_command(&self, hook: &HookConfig, event: &HookEvent) -> HookResult {
        let process_settings = match self
            .process_settings
            .as_ref()
            .map(|settings| settings.load())
            .transpose()
        {
            Ok(settings) => settings,
            Err(error) => return HookResult::block(error),
        };
        if process_settings.as_ref().is_some_and(|settings| {
            !settings.denied_read_roots.is_empty() || !settings.denied_write_roots.is_empty()
        }) {
            return HookResult::block(
                "Command hooks cannot enforce filesystem deny roots; execution denied",
            );
        }
        // 工具输入 JSON 绝不拼进命令文本（否则可注入 sh/cmd 元字符），
        // 只通过环境变量 POEM_HOOK_INPUT 传递；模板中的 {{input}} 替换为变量引用。
        let input_json = serde_json::to_string(&event.input).unwrap_or_default();
        let is_windows = cfg!(target_os = "windows");
        let command = hook_command_text(&hook.exec_target, is_windows);
        let mut hook_env = std::collections::HashMap::new();
        hook_env.insert(HOOK_INPUT_ENV.to_string(), input_json);

        // Windows 使用 cmd /c，Unix 使用 sh -c
        let (shell, flag) = if is_windows {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        #[cfg(windows)]
        let output = {
            use poem_sandbox::{
                FsAccessLevel, NetworkAccessLevel, SandboxCancellationToken, SandboxManager,
                SandboxPolicy,
            };
            // 模板引用 !VAR! 需要延迟展开 (/V:ON)；%VAR% 会在 cmd 解析元字符前展开，不安全。
            let mut cmd_args: Vec<String> = Vec::new();
            if hook.exec_target.contains("{{input}}") {
                cmd_args.push("/V:ON".into());
            }
            cmd_args.push(flag.into());
            cmd_args.push(command.clone());
            use std::os::windows::process::ExitStatusExt;
            struct CancelOnDrop(SandboxCancellationToken);
            impl Drop for CancelOnDrop {
                fn drop(&mut self) {
                    self.0.cancel();
                }
            }
            let Some(workspace) = self.workspace.as_ref() else {
                return HookResult::block("Command hook workspace is unavailable");
            };
            let mut policy = process_settings
                .map(|settings| settings.policy)
                .unwrap_or_else(|| {
                    SandboxPolicy::strict().with_writable_root(workspace.to_string_lossy())
                });
            if !matches!(
                policy.filesystem.level,
                FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite
            ) {
                policy = SandboxPolicy::strict().with_writable_root(workspace.to_string_lossy());
            }
            policy.network.level = NetworkAccessLevel::Disabled;
            policy.timeout_secs = hook.timeout_secs.max(1);
            // 沙箱只转发 allowed_env 中的变量，需显式放行 POEM_HOOK_INPUT。
            if !policy.allowed_env.iter().any(|name| name == HOOK_INPUT_ENV) {
                policy.allowed_env.push(HOOK_INPUT_ENV.to_string());
            }
            let cancellation = CancelOnDrop(SandboxCancellationToken::new());
            SandboxManager::new()
                .execute_with_context_controlled(
                    shell,
                    &cmd_args,
                    hook_env,
                    Some(workspace.clone()),
                    &policy,
                    cancellation.0.clone(),
                )
                .await
                .map(|result| std::process::Output {
                    status: std::process::ExitStatus::from_raw(result.exit_code as u32),
                    stdout: result.stdout.into_bytes(),
                    stderr: result.stderr.into_bytes(),
                })
                .map_err(std::io::Error::other)
        };
        #[cfg(not(windows))]
        let output = {
            let mut process = tokio::process::Command::new(shell);
            process
                .arg(flag)
                .arg(&command)
                .envs(&hook_env)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                // 超时/取消丢弃 future 时杀掉直接子进程。
                .kill_on_drop(true);
            if let Some(workspace) = &self.workspace {
                process.current_dir(workspace);
            }
            #[cfg(unix)]
            process.process_group(0);
            let child = match process.spawn() {
                Ok(child) => child,
                Err(error) => {
                    return HookResult::block(format!("Failed to execute command: {error}"));
                }
            };
            // 连同孙进程一起终止。
            #[cfg(unix)]
            let _process_group_guard = HookProcessGroupGuard::new(child.id());
            child.wait_with_output().await
        };

        match output {
            Ok(output) => {
                let stdout = poem_shell::decode_process_output(&output.stdout);
                let stderr = poem_shell::decode_process_output(&output.stderr);
                let exit_code = output.status.code().unwrap_or(1);

                // 对齐 TS：exit code 2 = 阻止操作
                if exit_code == 2 {
                    HookResult::block(if stderr.is_empty() { stdout } else { stderr })
                } else if output.status.success() {
                    Self::result_from_success_output(stdout, &command, &event.event_type)
                } else {
                    HookResult::block(format!(
                        "Command failed with exit code {}: {}",
                        exit_code,
                        if stderr.is_empty() { &stdout } else { &stderr }
                    ))
                }
            }
            Err(e) => HookResult::block(format!("Failed to execute command: {}", e)),
        }
    }

    /// 执行 HTTP 钩子。
    ///
    /// 对齐 TS `execHttpHook.ts`：POST JSON 到 URL，2xx = 允许。
    async fn execute_http(&self, hook: &HookConfig, event: &HookEvent) -> HookResult {
        let pinned = match check_http_target(&hook.exec_target, &self.http_allowlist) {
            Ok(pinned) => pinned,
            Err(error) => return HookResult::block(error.to_string()),
        };

        let input_json = serde_json::to_string(&event.input).unwrap_or_default();

        // 不跟随重定向：重定向目标未经 SSRF 检查。域名解析结果固定为已校验的地址，
        // 避免校验与实际连接之间的 DNS 重绑定。不使用系统/环境代理：代理会自行解析主机名，
        // 绕过上面固定的地址。
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(hook.timeout_secs.max(1)))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if let Some((host, addrs)) = &pinned {
            builder = builder.resolve_to_addrs(host, addrs);
        }
        let client = match builder.build() {
            Ok(client) => client,
            Err(error) => {
                return HookResult::block(format!("HTTP client setup failed: {error}"));
            }
        };
        let response = client
            .post(&hook.exec_target)
            .header("Content-Type", "application/json")
            .body(input_json)
            .send()
            .await;

        match response {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();

                if (200..300).contains(&status) {
                    Self::result_from_success_output(body, &hook.exec_target, &event.event_type)
                } else {
                    HookResult::block(format!("HTTP {} : {}", status, body))
                }
            }
            Err(e) => HookResult::block(format!("HTTP request failed: {}", e)),
        }
    }

    /// 执行 Agent 钩子。
    ///
    /// TS 版本通过 query loop、结构化输出工具、权限上下文和 transcript 读取完成。
    /// 当前 Rust 尚未具备这些运行时依赖，因此必须失败关闭，避免未执行却返回允许。
    async fn execute_agent(
        &self,
        hook: &HookConfig,
        event: &HookEvent,
        runtime: Option<&mut dyn HookRuntime>,
    ) -> HookResult {
        let Some(runtime) = runtime else {
            return HookResult::block(format!(
                "Agent hook '{}' requires query/runtime integration",
                hook.name
            ));
        };
        let json_input = serde_json::to_string(&event.input).unwrap_or_default();
        let processed_prompt = Self::add_arguments_to_prompt(&hook.exec_target, &json_input);
        match runtime
            .execute_agent_hook(hook, event, &processed_prompt)
            .await
        {
            Ok(response) => Self::result_from_structured_hook_response(hook, response, "Agent"),
            Err(error) => {
                let mut result = HookResult::allow();
                result.message = Some(format!("Error executing agent hook: {error}"));
                result
            }
        }
    }

    /// 执行 Prompt 钩子。
    ///
    /// TS 版本依赖 prompt hook helper、模型调用和结构化输出解析。
    /// 当前 Rust 尚未具备这些运行时依赖，因此必须失败关闭，避免未执行却返回允许。
    async fn execute_prompt(
        &self,
        hook: &HookConfig,
        event: &HookEvent,
        runtime: Option<&mut dyn HookRuntime>,
    ) -> HookResult {
        let Some(runtime) = runtime else {
            return HookResult::block(format!(
                "Prompt hook '{}' requires prompt/model runtime integration",
                hook.name
            ));
        };
        let json_input = serde_json::to_string(&event.input).unwrap_or_default();
        let processed_prompt = Self::add_arguments_to_prompt(&hook.exec_target, &json_input);
        match runtime
            .execute_prompt_hook(hook, event, &processed_prompt)
            .await
        {
            Ok(response) => Self::result_from_structured_hook_response(hook, response, "Prompt"),
            Err(error) => {
                let mut result = HookResult::allow();
                result.message = Some(format!("Error executing prompt hook: {error}"));
                result
            }
        }
    }

    /// 执行多个钩子并聚合结果。
    ///
    /// 对齐 TS `executeHooks()` 逻辑：任何一个钩子阻止则整体阻止。
    pub async fn execute_hooks(
        &self,
        hooks: &[&HookConfig],
        event: &HookEvent,
    ) -> AggregatedHookResult {
        self.execute_hooks_with_runtime(hooks, event, None).await
    }

    /// 使用可选 Agent/Prompt runtime 执行多个钩子并聚合结果。
    ///
    /// 该函数保留 TS `executeHooks()` 的短路语义：所有钩子按顺序执行，
    /// 第一个阻断结果成为整体阻断原因。runtime 会被顺序传入 Agent/Prompt
    /// 钩子；Command/HTTP 钩子不使用 runtime。
    pub async fn execute_hooks_with_runtime(
        &self,
        hooks: &[&HookConfig],
        event: &HookEvent,
        runtime: Option<&mut dyn HookRuntime>,
    ) -> AggregatedHookResult {
        let mut results = Vec::new();
        let mut blocked = false;
        let mut blocking_message = None;

        if let Some(runtime) = runtime {
            for hook in hooks {
                let result = self.execute_with_runtime(hook, event, Some(runtime)).await;
                if !result.allow && !blocked {
                    blocked = true;
                    blocking_message = result.message.clone();
                }
                results.push(HookExecutionResult {
                    hook_name: hook.name.clone(),
                    result,
                });
            }
        } else {
            for hook in hooks {
                let result = self.execute_with_runtime(hook, event, None).await;
                if !result.allow && !blocked {
                    blocked = true;
                    blocking_message = result.message.clone();
                }
                results.push(HookExecutionResult {
                    hook_name: hook.name.clone(),
                    result,
                });
            }
        }

        AggregatedHookResult {
            blocked,
            blocking_message,
            results,
        }
    }
}

/// 单个钩子执行结果。
#[derive(Debug, Clone)]
pub struct HookExecutionResult {
    /// 钩子名称。
    pub hook_name: String,
    /// 执行结果。
    pub result: HookResult,
}

/// 聚合钩子结果。
#[derive(Debug, Clone)]
pub struct AggregatedHookResult {
    /// 是否被阻止。
    pub blocked: bool,
    /// 阻止消息。
    pub blocking_message: Option<String>,
    /// 所有执行结果。
    pub results: Vec<HookExecutionResult>,
}

impl AggregatedHookResult {
    /// 获取 HookOutcome。
    pub fn outcome(&self) -> HookOutcome {
        if self.blocked {
            HookOutcome::Blocking {
                error: self.blocking_message.clone().unwrap_or_default(),
            }
        } else {
            HookOutcome::Success
        }
    }
}

impl Default for HookExecutor {
    fn default() -> Self {
        Self::new(30)
    }
}

/// 传递工具输入 JSON 给 command hook 的环境变量名。
const HOOK_INPUT_ENV: &str = "POEM_HOOK_INPUT";

/// 生成实际执行的命令文本：把模板中的 `{{input}}` 替换为 shell 变量引用，
/// 而不是替换为 JSON 内容本身，从而杜绝命令注入。
fn hook_command_text(template: &str, is_windows: bool) -> String {
    let reference = if is_windows {
        format!("!{HOOK_INPUT_ENV}!")
    } else {
        format!("\"${HOOK_INPUT_ENV}\"")
    };
    template.replace("{{input}}", &reference)
}

fn parse_prompt_arguments(args: &str) -> Vec<String> {
    args.split_whitespace().map(str::to_string).collect()
}

fn replace_indexed_arguments(input: &str, prefix: &str, args: &[String]) -> String {
    let mut output = String::new();
    let mut rest = input;
    while let Some(start) = rest.find(prefix) {
        output.push_str(&rest[..start]);
        let after_prefix = &rest[start + prefix.len()..];
        let Some(end) = after_prefix.find(']') else {
            output.push_str(&rest[start..]);
            return output;
        };
        let index_text = &after_prefix[..end];
        if let Ok(index) = index_text.parse::<usize>() {
            output.push_str(args.get(index).map(String::as_str).unwrap_or(""));
            rest = &after_prefix[end + 1..];
        } else {
            output.push_str(&rest[start..start + prefix.len() + end + 1]);
            rest = &after_prefix[end + 1..];
        }
    }
    output.push_str(rest);
    output
}

fn replace_shorthand_arguments(input: &str, args: &[String]) -> String {
    let chars = input.chars().collect::<Vec<_>>();
    let mut output = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit() {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                output.extend(chars[i..j].iter());
                i = j;
                continue;
            }
            let index = chars[i + 1..j]
                .iter()
                .collect::<String>()
                .parse::<usize>()
                .unwrap_or(usize::MAX);
            output.push_str(args.get(index).map(String::as_str).unwrap_or(""));
            i = j;
            continue;
        }
        output.push(chars[i]);
        i += 1;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::pre_tool_use_event;
    use crate::types::HookEventType;

    struct MockHookRuntime {
        agent_response: Result<StructuredHookResponse, String>,
        prompt_response: Result<StructuredHookResponse, String>,
        prompts: Vec<String>,
    }

    impl HookRuntime for MockHookRuntime {
        fn execute_agent_hook<'a>(
            &'a mut self,
            _hook: &HookConfig,
            _event: &HookEvent,
            processed_prompt: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<StructuredHookResponse, String>> + Send + 'a>>
        {
            self.prompts.push(processed_prompt.to_string());
            Box::pin(async move { self.agent_response.clone() })
        }

        fn execute_prompt_hook<'a>(
            &'a mut self,
            _hook: &HookConfig,
            _event: &HookEvent,
            processed_prompt: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<StructuredHookResponse, String>> + Send + 'a>>
        {
            self.prompts.push(processed_prompt.to_string());
            Box::pin(async move { self.prompt_response.clone() })
        }
    }

    #[tokio::test]
    async fn test_hook_executor_disabled() {
        let executor = HookExecutor::new(30);
        let hook = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo hello".to_string(),
            timeout_secs: 30,
            enabled: false,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;
        assert!(result.allow);
    }

    #[tokio::test]
    async fn test_hook_executor_command_success() {
        let workspace = tempfile::tempdir().unwrap();
        let executor = HookExecutor::new(30).with_workspace(workspace.path().to_owned());
        let hook = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo hello".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;
        assert!(result.allow);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn command_hook_rejects_deny_before_starting_the_process() {
        #[derive(Debug)]
        struct Settings(poem_shell::SandboxExecutionOptions);
        impl poem_shell::executor::LiveSandboxSettings for Settings {
            fn load(&self) -> Result<poem_shell::SandboxExecutionOptions, String> {
                Ok(self.0.clone())
            }
        }
        let workspace = tempfile::tempdir().unwrap();
        for read in [true, false] {
            let mut settings = poem_shell::SandboxExecutionOptions::disabled(workspace.path());
            if read {
                settings.denied_read_roots.push("secrets".into());
            } else {
                settings.denied_write_roots.push("secrets".into());
            }
            let hook = HookConfig {
                name: "deny".into(),
                event_type: HookEventType::PreToolUse,
                exec_type: HookExecType::Command,
                exec_target: "echo escaped>marker.txt".into(),
                timeout_secs: 5,
                enabled: true,
                tool_pattern: None,
                skill_root: None,
            };
            let executor = HookExecutor::new(5)
                .with_workspace(workspace.path().to_owned())
                .with_process_settings(std::sync::Arc::new(Settings(settings)));
            let result = executor
                .execute(&hook, &pre_tool_use_event("Read", &serde_json::json!({})))
                .await;
            assert!(!result.allow);
            assert!(result.message.unwrap().contains("deny roots"));
            assert!(!workspace.path().join("marker.txt").exists());
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn command_hook_is_confined_to_workspace_and_cannot_connect() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let outside = directory.path().join("secret.txt");
        std::fs::write(&outside, "outside secret").unwrap();
        std::fs::write(
            workspace.join("hook.cmd"),
            "@echo off\r\necho script-ran\r\n",
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let hook = HookConfig {
            name: "isolation".into(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            timeout_secs: 10,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
            exec_target: format!(
                "echo inside>inside.txt & type \"{}\" & call hook.cmd & type \"{}\" >nul 2>&1 && exit /b 77 & curl.exe --noproxy \"*\" --connect-timeout 1 http://{} >nul 2>&1 && exit /b 78 & echo confined",
                workspace.join("inside.txt").display(),
                outside.display(),
                listener.local_addr().unwrap(),
            ),
        };
        let result = HookExecutor::new(10)
            .with_workspace(workspace.clone())
            .execute(&hook, &pre_tool_use_event("Read", &serde_json::json!({})))
            .await;
        assert!(result.allow, "{result:?}");
        let output = result.message.unwrap();
        assert!(output.contains("confined"), "{output}");
        assert!(output.contains("script-ran"), "{output}");
        assert_eq!(
            std::fs::read_to_string(workspace.join("inside.txt"))
                .unwrap()
                .trim(),
            "inside"
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn test_hook_executor_command_exit_code_2_blocks() {
        let workspace = tempfile::tempdir().unwrap();
        let executor = HookExecutor::new(30).with_workspace(workspace.path().to_owned());
        // 使用 exit 2 来模拟阻止
        let cmd = if cfg!(target_os = "windows") {
            "cmd /C exit 2"
        } else {
            "sh -c 'exit 2'"
        };
        let hook = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: cmd.to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;
        assert!(!result.allow);
    }

    #[tokio::test]
    async fn test_aggregated_result() {
        let workspace = tempfile::tempdir().unwrap();
        let executor = HookExecutor::new(30).with_workspace(workspace.path().to_owned());
        let hook1 = HookConfig {
            name: "hook1".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo ok".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let hook2 = HookConfig {
            name: "hook2".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo ok".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute_hooks(&[&hook1, &hook2], &event).await;
        assert!(!result.blocked);
        assert_eq!(result.results.len(), 2);
    }

    #[tokio::test]
    async fn test_aggregated_result_passes_runtime_to_prompt_hook() {
        let executor = HookExecutor::new(30);
        let hook = HookConfig {
            name: "prompt_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Prompt,
            exec_target: "review $0".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!("alpha beta"));
        let mut runtime = MockHookRuntime {
            agent_response: Ok(StructuredHookResponse::ok()),
            prompt_response: Ok(StructuredHookResponse::ok()),
            prompts: Vec::new(),
        };

        let result = executor
            .execute_hooks_with_runtime(&[&hook], &event, Some(&mut runtime))
            .await;

        assert!(!result.blocked);
        assert_eq!(runtime.prompts, vec![r#"review "alpha"#]);
    }

    #[test]
    fn test_success_output_json_block_decision_blocks() {
        let result = HookExecutor::result_from_success_output(
            r#"{"decision":"block","reason":"Denied by JSON hook"}"#.to_string(),
            "hook-command",
            &HookEventType::PreToolUse,
        );

        assert!(!result.allow);
        assert_eq!(result.message.as_deref(), Some("Denied by JSON hook"));
        assert_eq!(
            result.permission_behavior,
            Some(HookPermissionBehavior::Deny)
        );
        assert_eq!(
            result.permission_decision_reason.as_deref(),
            Some("Denied by JSON hook")
        );
    }

    #[test]
    fn test_success_output_json_pre_tool_use_updates_input() {
        let result = HookExecutor::result_from_success_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "permissionDecisionReason": "validated",
                    "updatedInput": {"file_path":"safe.txt"},
                    "additionalContext": "extra context"
                }
            }"#
            .to_string(),
            "callback",
            &HookEventType::PreToolUse,
        );

        assert!(result.allow);
        assert_eq!(
            result.permission_behavior,
            Some(HookPermissionBehavior::Allow)
        );
        assert_eq!(
            result.permission_decision_reason.as_deref(),
            Some("validated")
        );
        assert_eq!(
            result.modified_input,
            Some(serde_json::json!({"file_path":"safe.txt"}))
        );
        assert_eq!(result.additional_contexts, vec!["extra context"]);
    }

    #[test]
    fn test_success_output_json_post_tool_use_updates_mcp_output() {
        let result = HookExecutor::result_from_success_output(
            r#"{
                "hookSpecificOutput": {
                    "hookEventName": "PostToolUse",
                    "updatedMCPToolOutput": {"content":"rewritten"},
                    "additionalContext": "post context"
                }
            }"#
            .to_string(),
            "callback",
            &HookEventType::PostToolUse,
        );

        assert!(result.allow);
        assert_eq!(
            result.updated_mcp_tool_output,
            Some(serde_json::json!({"content":"rewritten"}))
        );
        assert_eq!(
            result.output,
            Some(serde_json::json!({"content":"rewritten"}))
        );
        assert_eq!(result.additional_contexts, vec!["post context"]);
    }

    #[test]
    fn test_success_output_json_continue_false_sets_stop_fields() {
        let result = HookExecutor::result_from_success_output(
            r#"{"continue":false,"stopReason":"stop requested"}"#.to_string(),
            "hook-command",
            &HookEventType::PostToolUseFailure,
        );

        assert!(result.allow);
        assert!(result.prevent_continuation);
        assert_eq!(result.stop_reason.as_deref(), Some("stop requested"));
    }

    #[test]
    fn test_success_output_json_async_fails_closed() {
        let result = HookExecutor::result_from_success_output(
            r#"{"async":true,"asyncTimeout":1000}"#.to_string(),
            "hook-command",
            &HookEventType::PreToolUse,
        );

        assert!(!result.allow);
        assert!(result.message.as_deref().is_some_and(|message| {
            message.contains("async hook output requires hook runtime registry")
        }));
    }

    #[test]
    fn test_success_output_json_mismatched_event_fails_closed() {
        let result = HookExecutor::result_from_success_output(
            r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse"}}"#.to_string(),
            "hook-command",
            &HookEventType::PreToolUse,
        );

        assert!(!result.allow);
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("does not match expected event"))
        );
    }

    #[tokio::test]
    async fn test_http_hook_blocks_private_address_before_request() {
        let executor = HookExecutor::new(30);
        let hook = HookConfig {
            name: "http_private".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Http,
            exec_target: "http://169.254.169.254/latest/meta-data".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;

        assert!(!result.allow);
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("SSRF blocked"))
        );
    }

    fn spawn_one_shot_http_server(response: &'static str) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (port, handle)
    }

    fn http_hook_to(url: String) -> HookConfig {
        HookConfig {
            name: "http_local".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Http,
            exec_target: url,
            timeout_secs: 5,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        }
    }

    #[tokio::test]
    async fn test_http_hook_blocks_loopback_by_default() {
        let executor = HookExecutor::new(30);
        let hook = http_hook_to("http://127.0.0.1:9/hook".to_string());
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;

        assert!(!result.allow);
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("loopback"))
        );
    }

    #[tokio::test]
    async fn test_http_hook_allowlisted_loopback_is_called() {
        let (port, server) = spawn_one_shot_http_server(
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let executor = HookExecutor::new(30).with_http_allowlist(vec!["127.0.0.1".to_string()]);
        let hook = http_hook_to(format!("http://127.0.0.1:{port}/hook"));
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;

        assert!(result.allow, "{result:?}");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn test_http_hook_does_not_follow_redirects() {
        let (port, server) = spawn_one_shot_http_server(
            "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let executor = HookExecutor::new(30).with_http_allowlist(vec!["127.0.0.1".to_string()]);
        let hook = http_hook_to(format!("http://127.0.0.1:{port}/hook"));
        let event = pre_tool_use_event("Read", &serde_json::json!({}));
        let result = executor.execute(&hook, &event).await;

        assert!(!result.allow);
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("HTTP 302"))
        );
        server.join().unwrap();
    }

    #[tokio::test]
    async fn test_agent_and_prompt_hooks_fail_closed_until_runtime_exists() {
        let executor = HookExecutor::new(30);
        let event = pre_tool_use_event("Read", &serde_json::json!({}));

        let agent_hook = HookConfig {
            name: "agent_hook".to_string(),
            event_type: HookEventType::Stop,
            exec_type: HookExecType::Agent,
            exec_target: "verify plan".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let agent_result = executor.execute(&agent_hook, &event).await;
        assert!(!agent_result.allow);
        assert!(
            agent_result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("requires query/runtime integration"))
        );

        let prompt_hook = HookConfig {
            name: "prompt_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Prompt,
            exec_target: "review input".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let prompt_result = executor.execute(&prompt_hook, &event).await;
        assert!(!prompt_result.allow);
        assert!(
            prompt_result.message.as_deref().is_some_and(
                |message| message.contains("requires prompt/model runtime integration")
            )
        );
    }

    #[tokio::test]
    async fn test_prompt_hook_runtime_ok_allows() {
        let executor = HookExecutor::new(30);
        let hook = HookConfig {
            name: "prompt_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Prompt,
            exec_target: "review $ARGUMENTS".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = pre_tool_use_event("Read", &serde_json::json!({"file":"a.txt"}));
        let mut runtime = MockHookRuntime {
            agent_response: Ok(StructuredHookResponse::ok()),
            prompt_response: Ok(StructuredHookResponse::ok()),
            prompts: Vec::new(),
        };

        let result = executor
            .execute_with_runtime(&hook, &event, Some(&mut runtime))
            .await;

        assert!(result.allow);
        assert_eq!(runtime.prompts, vec![r#"review {"file":"a.txt"}"#]);
    }

    #[tokio::test]
    async fn test_prompt_hook_runtime_not_met_blocks_stop() {
        let executor = HookExecutor::new(30);
        let hook = HookConfig {
            name: "prompt_hook".to_string(),
            event_type: HookEventType::Stop,
            exec_type: HookExecType::Prompt,
            exec_target: "verify".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = HookEvent {
            event_type: HookEventType::Stop,
            tool_name: None,
            input: serde_json::json!({"stop":true}),
            timestamp: chrono::Utc::now(),
        };
        let mut runtime = MockHookRuntime {
            agent_response: Ok(StructuredHookResponse::ok()),
            prompt_response: Ok(StructuredHookResponse::not_met("plan incomplete")),
            prompts: Vec::new(),
        };

        let result = executor
            .execute_with_runtime(&hook, &event, Some(&mut runtime))
            .await;

        assert!(!result.allow);
        assert!(result.prevent_continuation);
        assert_eq!(result.stop_reason.as_deref(), Some("plan incomplete"));
        assert_eq!(
            result.message.as_deref(),
            Some("Prompt hook condition was not met: plan incomplete")
        );
        assert_eq!(
            runtime.prompts,
            vec!["verify\n\nARGUMENTS: {\"stop\":true}"]
        );
    }

    #[tokio::test]
    async fn test_agent_hook_runtime_error_is_non_blocking_like_ts() {
        let executor = HookExecutor::new(30);
        let hook = HookConfig {
            name: "agent_hook".to_string(),
            event_type: HookEventType::Stop,
            exec_type: HookExecType::Agent,
            exec_target: "verify $ARGUMENTS[0] $0".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let event = HookEvent {
            event_type: HookEventType::Stop,
            tool_name: None,
            input: serde_json::json!("alpha beta"),
            timestamp: chrono::Utc::now(),
        };
        let mut runtime = MockHookRuntime {
            agent_response: Err("model unavailable".to_string()),
            prompt_response: Ok(StructuredHookResponse::ok()),
            prompts: Vec::new(),
        };

        let result = executor
            .execute_with_runtime(&hook, &event, Some(&mut runtime))
            .await;

        assert!(result.allow);
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("Error executing agent hook"))
        );
        assert_eq!(runtime.prompts, vec![r#"verify "alpha "alpha"#]);
    }

    #[test]
    fn test_add_arguments_to_prompt_replaces_ts_core_placeholders() {
        assert_eq!(
            HookExecutor::add_arguments_to_prompt("$ARGUMENTS | $ARGUMENTS[1] | $0", "a b"),
            "a b | b | a"
        );
        assert_eq!(
            HookExecutor::add_arguments_to_prompt("plain", "a b"),
            "plain\n\nARGUMENTS: a b"
        );
    }

    #[test]
    fn hook_command_text_replaces_input_with_env_reference_only() {
        assert_eq!(
            hook_command_text("echo {{input}}", false),
            "echo \"$POEM_HOOK_INPUT\""
        );
        assert_eq!(
            hook_command_text("echo {{input}}", true),
            "echo !POEM_HOOK_INPUT!"
        );
        assert!(!hook_command_text("x {{input}}", false).contains(";"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn command_hook_passes_hostile_input_through_env_not_shell_text() {
        let marker = std::env::temp_dir().join(format!("poem_hook_pwned_{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let payload = format!(
            "x\"; touch {}; echo \"$(touch {})",
            marker.display(),
            marker.display()
        );
        let event = pre_tool_use_event("Bash", &serde_json::json!({ "command": payload }));
        let hook = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "printf %s {{input}} > /dev/null".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        let executor = HookExecutor::new(30);
        let _ = executor.execute(&hook, &event).await;
        assert!(!marker.exists(), "hostile input must not execute as shell");
    }
}
