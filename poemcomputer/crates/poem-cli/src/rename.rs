//! 重命名会话命令。

use crate::{CliContext, CliError};
use poem_api::{ModelProvider, ModelRequest};
use poem_i18n::{t, t_with_params};
use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CURRENT_TRANSCRIPT_PATH_KEYS: &[&str] = &[
    "currentTranscriptPath",
    "current_session_transcript_path",
    "transcriptPath",
];

const CURRENT_SESSION_ID_KEYS: &[&str] = &["currentSessionId", "current_session_id", "sessionId"];

const TEAMMATE_AGENT_ID_KEYS: &[&str] = &[
    "teammate.agentId",
    "team.agentId",
    "agentId",
    "POEM_CODE_AGENT_ID",
];

const TEAMMATE_TEAM_NAME_KEYS: &[&str] = &[
    "teammate.teamName",
    "team.teamName",
    "teamName",
    "POEM_CODE_TEAM_NAME",
];

const IN_PROCESS_TEAMMATE_KEYS: &[&str] = &[
    "teammate.inProcess",
    "teammate.isInProcess",
    "isInProcessTeammate",
];

const GENERATE_SESSION_NAME_SYSTEM_PROMPT: &str = "Generate a short kebab-case name (2-4 words) that captures the main topic of this conversation. Use lowercase words separated by hyphens. Examples: \"fix-login-bug\", \"add-auth-feature\", \"refactor-api-client\", \"debug-test-failures\". Return JSON with a \"name\" field.";
const GENERATE_SESSION_NAME_OUTPUT_FORMAT_JSON: &str = r#"{"type":"json_schema","schema":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}}"#;
const GENERATE_SESSION_NAME_FAILED_DEBUG_KEY: &str = "debug.generatesessionnameFailed";

const SMALL_FAST_MODEL_KEYS: &[&str] = &[
    "POEMAI_SMALL_FAST_MODEL",
    "poemai.smallFastModel",
    "smallFastModel",
    "small_fast_model",
];

/// 渲染重命名命令输出。
///
/// `context` 是 CLI 上下文；`new_name` 是新会话名称。旧 TS `/rename <name>` 会把名称 trim 后
/// 追加为 `custom-title`，再追加为 `agent-name`，用于 resume 列表和 prompt bar 显示。
pub fn render_rename(context: &mut CliContext, new_name: &str) -> Result<String, CliError> {
    if is_teammate_context(context) {
        return Ok("messages.cannotRenameTeammate".to_string());
    }
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.sessionNameCannotBeEmpty").to_string(),
        });
    }
    let transcript_path = current_transcript_path(context)?;
    let session_id = current_session_id(context, &transcript_path)?;

    append_legacy_metadata_entry(
        &transcript_path,
        serde_json::json!({
            "type": "custom-title",
            "customTitle": new_name,
            "sessionId": session_id,
        }),
    )?;
    sync_bridge_session_title_best_effort(context, new_name);
    append_legacy_metadata_entry(
        &transcript_path,
        serde_json::json!({
            "type": "agent-name",
            "agentName": new_name,
            "sessionId": session_id,
        }),
    )?;

    Ok("messages.sessionRenamedTo".to_string())
}

/// 使用当前上下文尝试自动生成会话名称。
///
/// 对齐 TS `generateSessionName(...)` 的外层行为：conversation text 为空时直接返回 `None`；
/// provider 缺失、请求失败或响应不是 `{ "name": string }` 时返回 `None`，由调用方显示
/// `messages.couldNotGenerateName`。真实 provider 只有在配置齐全时才会构造，不伪造成功。
pub fn generate_session_name(
    context: &CliContext,
    conversation_text: &str,
) -> Result<Option<String>, CliError> {
    let Some(model) = generated_name_model(context) else {
        return Ok(None);
    };
    let Some(provider) = crate::runtime::build_http_provider_for_model(context, model) else {
        return Ok(None);
    };
    let provider = provider.with_network_guard(crate::runtime::model_api_network_guard(context));
    Ok(generate_session_name_with_provider(
        conversation_text,
        &provider,
        provider.model(),
    ))
}

/// 使用注入 provider 生成会话名称。
///
/// 保持命名查询的原生 JSON 输出和无工具约束，传输采用流式协议；model 是调用方已解析的实际模型，
/// 同时决定模型族提示词，不强制使用某个上游小模型。
pub fn generate_session_name_with_provider<P: ModelProvider>(
    conversation_text: &str,
    provider: &P,
    model: &str,
) -> Option<String> {
    generate_session_name_with_provider_and_debug_logger(
        conversation_text,
        provider,
        model,
        log_generate_session_name_failure_for_debugging,
    )
}

/// 使用注入 provider 和调试日志回调生成会话名称。
fn generate_session_name_with_provider_and_debug_logger<P, F>(
    conversation_text: &str,
    provider: &P,
    model: &str,
    log_debug_error: F,
) -> Option<String>
where
    P: ModelProvider,
    F: Fn(&str),
{
    let conversation_text = conversation_text.trim();
    if conversation_text.is_empty() {
        return None;
    }
    let request = ModelRequest::new(
        SessionId::new("rename_generate_name").ok()?,
        model,
        vec![Message::text(
            MessageRole::User,
            conversation_text.to_string(),
        )],
    )
    .ok()?
    .with_system_prompt(format!(
        "{}\n{}\n\nHost output contract: {}",
        poem_agent::builtin_prompts::auxiliary(&model, "title").unwrap_or(""),
        poem_agent::builtin_prompt_catalog::scenario(&model, "title"),
        GENERATE_SESSION_NAME_SYSTEM_PROMPT
    ))
    .with_output_format_json(GENERATE_SESSION_NAME_OUTPUT_FORMAT_JSON)
    .with_query_source("rename_generate_name")
    .with_non_interactive_session(false)
    .with_append_system_prompt(false)
    .with_mcp_tools(Vec::new())
    .with_stream(true);
    let response = match provider.stream_message(request) {
        Ok(response) => response,
        Err(_error) => {
            log_debug_error(GENERATE_SESSION_NAME_FAILED_DEBUG_KEY);
            return None;
        }
    };
    let Some(content) = response
        .events
        .iter()
        .rev()
        .find_map(|event| match event {
            QueryEvent::Message { message } if message.role == MessageRole::Assistant => {
                Some(message.text_content())
            }
            _ => None,
        })
        .or_else(|| {
            let deltas = response
                .events
                .iter()
                .filter_map(|event| match event {
                    QueryEvent::AssistantDelta { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("");
            (!deltas.is_empty()).then_some(deltas)
        })
    else {
        log_debug_error(GENERATE_SESSION_NAME_FAILED_DEBUG_KEY);
        return None;
    };
    parse_generated_session_name_json(&content)
}

/// 记录自动命名失败调试日志。
fn log_generate_session_name_failure_for_debugging(message: &str) {
    tracing::error!(target: "poem_cli::rename", "{message}");
}

/// 解析命名查询返回的 JSON。
///
/// TS 使用 `safeParseJSON(content)`，仅当解析结果是 object 且 `name` 字段为 string 时返回。
pub fn parse_generated_session_name_json(content: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(content).ok()?;
    let object = value.as_object()?;
    object
        .get("name")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// 读取自动命名使用的模型。
fn generated_name_model(context: &CliContext) -> Option<&str> {
    SMALL_FAST_MODEL_KEYS
        .iter()
        .find_map(|key| {
            context.config.get(*key).and_then(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            })
        })
        .or(context.runtime_config.project.api.model.as_deref())
}

/// 尽力同步 Bridge 会话标题。
///
/// TS `/rename` 在写入 custom title 后，会对当前 `replBridgeSessionId` 执行非阻塞
/// `updateBridgeSessionTitle(...)`，并吞掉所有错误。Rust 迁移阶段只有在上层显式注入
/// bridge session、base URL 和 access token 时才发起真实 PATCH；任何错误都不影响本地
/// transcript 写入和成功文案。
fn sync_bridge_session_title_best_effort(context: &CliContext, new_name: &str) {
    let Some(session_id) = bridge_session_id(context) else {
        return;
    };
    let Some(config) = bridge_title_api_config(context) else {
        return;
    };
    let mut client = poem_remote::BridgeApiClient::new(config)
        .with_network_guard(crate::runtime::model_api_network_guard(context));
    let _ = client.update_session_title(&session_id, new_name);
}

/// 读取当前 Bridge session ID。
fn bridge_session_id(context: &CliContext) -> Option<String> {
    [
        "replBridgeSessionId",
        "bridge.replBridgeSessionId",
        "bridge.sessionId",
    ]
    .iter()
    .find_map(|key| {
        context.config.get(*key).and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
    })
}

/// 构造 Bridge title sync 所需的 API 配置。
fn bridge_title_api_config(context: &CliContext) -> Option<poem_remote::BridgeApiConfig> {
    let base_url = context
        .config
        .get("bridge.apiBaseUrl")
        .or_else(|| context.config.get("apiBaseUrl"))
        .or_else(|| context.config.get("base_url"))
        .and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })?;
    let access_token = context
        .config
        .get("bridge.accessToken")
        .or_else(|| context.config.get("auth.token"))
        .or_else(|| context.config.get("apiKey"))
        .and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })?;
    let runner_version = context
        .config
        .get("bridge.runnerVersion")
        .cloned()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let timeout = context
        .config
        .get("bridge.timeoutMs")
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(10));
    let trusted_device_token = context.config.get("bridge.trustedDeviceToken").cloned();

    Some(poem_remote::BridgeApiConfig {
        base_url,
        access_token,
        runner_version,
        timeout,
        trusted_device_token,
    })
}

/// 判断当前上下文是否是 TS `isTeammate()` 语义下的队友会话。
///
/// 旧版优先检查进程内 teammate context；若没有，则要求动态 team context 同时具备
/// agentId 和 teamName。Rust 迁移阶段通过 `CliContext.config` 注入这些中性信号。
pub(crate) fn is_teammate_context(context: &CliContext) -> bool {
    if IN_PROCESS_TEAMMATE_KEYS
        .iter()
        .any(|key| config_truthy(context, key))
    {
        return true;
    }
    has_non_empty_config(context, TEAMMATE_AGENT_ID_KEYS)
        && has_non_empty_config(context, TEAMMATE_TEAM_NAME_KEYS)
}

/// 判断配置键是否存在且是 TS 常见 truthy 字符串。
fn config_truthy(context: &CliContext, key: &str) -> bool {
    context
        .config
        .get(key)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// 判断候选配置键中是否存在非空值。
fn has_non_empty_config(context: &CliContext, keys: &[&str]) -> bool {
    keys.iter().any(|key| {
        context
            .config
            .get(*key)
            .is_some_and(|value| !value.trim().is_empty())
    })
}

/// 从 CLI 上下文读取当前 transcript 路径。
///
/// TS 通过 `getTranscriptPath()` 读取当前会话文件；Rust 非交互命令迁移阶段由上层注入路径。
pub(crate) fn current_transcript_path(context: &CliContext) -> Result<PathBuf, CliError> {
    CURRENT_TRANSCRIPT_PATH_KEYS
        .iter()
        .find_map(|key| {
            context.config.get(*key).and_then(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| Path::new(trimmed).to_path_buf())
            })
        })
        .ok_or_else(|| CliError::Config {
            reason: t("cli.missingCurrentTranscriptPath").to_string(),
        })
}

/// 从 CLI 上下文读取当前 sessionId。
///
/// TS `/rename` 使用 `getSessionId()` 作为元数据 sessionId，即使 transcript 还没有消息也能写入。
/// 迁移阶段由上层注入当前 sessionId；若缺省，则回退到从 legacy JSONL 文件推断。
pub(crate) fn current_session_id(
    context: &CliContext,
    transcript_path: &Path,
) -> Result<String, CliError> {
    CURRENT_SESSION_ID_KEYS
        .iter()
        .find_map(|key| {
            context.config.get(*key).and_then(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            })
        })
        .map(Ok)
        .unwrap_or_else(|| infer_session_id_from_transcript(transcript_path))
}

/// 从 legacy JSONL transcript 推断当前 sessionId。
///
/// `saveCustomTitle(getSessionId(), ..., getTranscriptPath())` 使用当前进程 sessionId；迁移阶段的
/// 非交互命令没有该全局状态，因此读取 transcript 中最后一个带 `sessionId` 的 JSONL 条目。
fn infer_session_id_from_transcript(path: &Path) -> Result<String, CliError> {
    let text = fs::read_to_string(path).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.readCurrentTranscriptFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?;
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = serde_json::from_str::<Value>(trimmed).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.parseCurrentTranscriptFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
        if let Some(session_id) = value.get("sessionId").and_then(Value::as_str) {
            return Ok(session_id.to_string());
        }
    }
    Err(CliError::Config {
        reason: t("cli.currentTranscriptMissingSessionId").to_string(),
    })
}

/// 追加 legacy JSONL 元数据条目。
///
/// TS `appendEntryToFile` 直接追加 `json + '\n'`；这里保持同样的顺序和换行行为。
pub(crate) fn append_legacy_metadata_entry(path: &Path, value: Value) -> Result<(), CliError> {
    poem_session::enqueue_and_flush_jsonl_value(path, &value).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.appendSessionMetadataFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_api::{ApiError, ModelStreamResponse, Usage};
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn accept_with_deadline(listener: &TcpListener) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Windows 可能在接受的套接字上继承监听器的非阻塞模式。
                    // 在固定装置应用读取超时之前恢复阻塞模式；
                    // 否则第一次读取可能虚假返回 WSAEWOULDBLOCK。
                    stream.set_nonblocking(false).unwrap();
                    return stream;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "timed out waiting for rename Bridge fixture request"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("rename Bridge fixture accept failed: {error}"),
            }
        }
    }

    fn temp_context(name: &str) -> CliContext {
        let mut context = CliContext::snapshot();
        let root =
            std::env::temp_dir().join(format!("poem-cli-rename-{}-{}", name, std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(&root).unwrap();
        context.workspace_root = root;
        context
    }

    #[test]
    fn rename_rejects_empty() {
        let mut context = CliContext::snapshot();
        assert!(render_rename(&mut context, "   ").is_err());
    }

    struct RecordingNameProvider {
        request: RefCell<Option<ModelRequest>>,
        response_text: String,
    }

    impl RecordingNameProvider {
        fn new(response_text: &str) -> Self {
            Self {
                request: RefCell::new(None),
                response_text: response_text.to_string(),
            }
        }
    }

    impl ModelProvider for RecordingNameProvider {
        fn name(&self) -> &'static str {
            "recording-name-provider"
        }

        fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            *self.request.borrow_mut() = Some(request);
            Ok(ModelStreamResponse {
                events: vec![QueryEvent::Message {
                    message: Message::text(MessageRole::Assistant, self.response_text.clone()),
                }],
                usage: Usage::default(),
                stop_reason: Some("end_turn".to_string()),
            })
        }
    }

    struct FailingNameProvider;

    impl ModelProvider for FailingNameProvider {
        fn name(&self) -> &'static str {
            "failing-name-provider"
        }

        fn stream_message(&self, _request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            Err(ApiError::ProviderUnavailable {
                reason: "network unavailable".to_string(),
            })
        }
    }

    #[test]
    fn generated_session_name_parses_only_object_name_string_like_ts_safe_parse_json() {
        assert_eq!(
            parse_generated_session_name_json(r#"{"name":"fix-login-bug"}"#).as_deref(),
            Some("fix-login-bug")
        );
        assert_eq!(parse_generated_session_name_json(r#"{"name":123}"#), None);
        assert_eq!(
            parse_generated_session_name_json(r#"["fix-login-bug"]"#),
            None
        );
        assert_eq!(parse_generated_session_name_json("not json"), None);
    }

    #[test]
    fn generate_session_name_with_provider_matches_ts_query_haiku_request_shape() {
        let provider = RecordingNameProvider::new(r#"{"name":"debug-test-failures"}"#);

        let generated =
            generate_session_name_with_provider("User: tests fail", &provider, "haiku-test")
                .unwrap();

        assert_eq!(generated, "debug-test-failures");
        let request = provider.request.borrow();
        let request = request.as_ref().unwrap();
        assert_eq!(request.model, "haiku-test");
        assert!(
            request
                .system_prompt
                .as_deref()
                .unwrap()
                .ends_with(GENERATE_SESSION_NAME_SYSTEM_PROMPT)
        );
        assert_eq!(request.messages.len(), 1);
        assert_eq!(request.messages[0].role, MessageRole::User);
        assert_eq!(request.messages[0].text_content(), "User: tests fail");
        assert!(request.tools.is_empty());
        assert_eq!(
            request.output_format_json.as_deref(),
            Some(GENERATE_SESSION_NAME_OUTPUT_FORMAT_JSON)
        );
        assert_eq!(
            request.query_source.as_deref(),
            Some("rename_generate_name")
        );
        assert!(!request.is_non_interactive_session);
        assert!(!request.has_append_system_prompt);
        assert!(request.mcp_tools.is_empty());
        assert!(request.stream);
    }

    #[test]
    fn generate_session_name_with_provider_logs_debug_key_on_provider_failure_like_ts_catch() {
        let logs = RefCell::new(Vec::new());

        let generated = generate_session_name_with_provider_and_debug_logger(
            "User: tests fail",
            &FailingNameProvider,
            "haiku-test",
            |message| logs.borrow_mut().push(message.to_string()),
        );

        assert_eq!(generated, None);
        assert_eq!(
            logs.into_inner(),
            vec![GENERATE_SESSION_NAME_FAILED_DEBUG_KEY.to_string()]
        );
    }

    #[test]
    fn generated_name_model_defaults_to_selected_model_and_binds_resolved_provider() {
        let mut context = temp_context("small-fast-default");
        for (alias, model) in [
            ("gpt-title-alias", "claude-sonnet-4-5"),
            ("claude-title-alias", "gpt-6.1-sol"),
            ("title-alias", "deepseek-v3"),
        ] {
            let (endpoint, server) = crate::memos_openai_runtime::tests::server(
                200,
                serde_json::json!({
                    "id":"title-fixture","object":"chat.completion","model":model,
                    "choices":[{"index":0,"message":{"role":"assistant","content":"{\"name\":\"fix-title-routing\"}"},"finish_reason":"stop"}],
                    "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                }),
            );
            context.runtime_config.project.api.base_url = Some(endpoint);
            context.runtime_config.project.api.api_key = Some("title-fixture-key".into());
            context.runtime_config.project.api.provider = Some("openai".into());
            context.runtime_config.project.api.format = "openai".into();
            context.runtime_config.project.api.retry_count = Some(0);
            context.runtime_config.project.api.timeout_ms = Some(3000);
            let main_model = if alias == "title-alias" {
                "gpt-main"
            } else {
                alias
            };
            context.runtime_config.project.api.model = Some(main_model.into());
            if alias == "title-alias" {
                context
                    .config
                    .insert("POEMAI_SMALL_FAST_MODEL".into(), alias.into());
            }
            context
                .runtime_config
                .project
                .model_overrides
                .insert(alias.into(), model.into());
            assert_eq!(generated_name_model(&context), Some(alias));
            let generated = generate_session_name(&context, "User: fix title routing").unwrap();
            let wire = server.join().unwrap();
            let body: Value = serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], model);
            assert_eq!(generated.as_deref(), Some("fix-title-routing"));
            let system = body["messages"][0]["content"].as_str().unwrap();
            let title_source = if model == "deepseek-v3" {
                poem_agent::builtin_prompts::auxiliary(model, "title").unwrap()
            } else {
                "claude/system-prompts/agent-prompt-rename-auto-generate-session-name.md"
            };
            assert!(system.contains(title_source));
            assert!(system.contains(GENERATE_SESSION_NAME_SYSTEM_PROMPT));
            assert!(!system.contains("{{host."));
            assert_eq!(
                context.runtime_config.project.api.model.as_deref(),
                Some(main_model)
            );
        }
        context.config.remove("POEMAI_SMALL_FAST_MODEL");
        context.runtime_config.project.api.model = None;
        assert!(generated_name_model(&context).is_none());
        assert!(
            generate_session_name(&context, "User: title")
                .unwrap()
                .is_none()
        );

        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn generated_name_model_uses_small_fast_override_like_ts_env() {
        let mut context = temp_context("small-fast-override");
        context.config.insert(
            "POEMAI_SMALL_FAST_MODEL".to_string(),
            "custom-haiku-fast".to_string(),
        );

        assert_eq!(generated_name_model(&context), Some("custom-haiku-fast"));

        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn generate_session_name_with_provider_returns_none_for_empty_or_invalid_response_like_ts() {
        let provider = RecordingNameProvider::new(r#"{"title":"wrong-field"}"#);

        assert_eq!(
            generate_session_name_with_provider("", &provider, "haiku-test"),
            None
        );
        assert_eq!(
            generate_session_name_with_provider("hello", &provider, "haiku-test"),
            None
        );
    }

    #[test]
    fn rename_blocks_teammate_like_ts_without_writing_metadata() {
        let mut context = temp_context("teammate");
        let transcript_path = context.workspace_root.join("session.jsonl");
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context
            .config
            .insert("teammate.agentId".to_string(), "agent-1".to_string());
        context
            .config
            .insert("teammate.teamName".to_string(), "team-a".to_string());

        let output = render_rename(&mut context, "Blocked Name").unwrap();

        assert_eq!(output, "messages.cannotRenameTeammate");
        assert!(!transcript_path.exists());
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn rename_requires_agent_id_and_team_name_for_dynamic_teammate_like_ts() {
        let mut context = temp_context("partial-teammate");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::write(
            &transcript_path,
            r#"{"type":"user","sessionId":"44444444-4444-4444-8444-444444444444","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context
            .config
            .insert("teammate.agentId".to_string(), "agent-1".to_string());

        let output = render_rename(&mut context, "Allowed Name").unwrap();

        assert_eq!(output, "messages.sessionRenamedTo");
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["customTitle"], "Allowed Name");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn rename_appends_custom_title_then_agent_name_like_ts() {
        let mut context = temp_context("append");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::write(
            &transcript_path,
            r#"{"type":"user","uuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );

        let output = render_rename(&mut context, "  My Session  ").unwrap();

        assert_eq!(output, "messages.sessionRenamedTo");
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["type"], "custom-title");
        assert_eq!(rows[1]["customTitle"], "My Session");
        assert_eq!(rows[1]["sessionId"], "11111111-1111-4111-8111-111111111111");
        assert_eq!(rows[2]["type"], "agent-name");
        assert_eq!(rows[2]["agentName"], "My Session");
        assert_eq!(rows[2]["sessionId"], "11111111-1111-4111-8111-111111111111");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn rename_syncs_bridge_title_between_custom_title_and_agent_name_like_ts() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buffer = [0_u8; 4096];
            let size = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..size]).to_string();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            request
        });

        let mut context = temp_context("bridge-title");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::write(
            &transcript_path,
            r#"{"type":"user","sessionId":"55555555-5555-4555-8555-555555555555","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context
            .config
            .insert("replBridgeSessionId".to_string(), "cse_rename".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "bridge-token".to_string());

        let output = render_rename(&mut context, "Bridge Title").unwrap();
        let request = handle.join().unwrap();

        assert_eq!(output, "messages.sessionRenamedTo");
        assert!(request.starts_with("PATCH /v1/sessions/session_rename "));
        assert!(request.contains("authorization: Bearer bridge-token"));
        assert!(request.contains(r#"{"title":"Bridge Title"}"#));
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows[1]["type"], "custom-title");
        assert_eq!(rows[2]["type"], "agent-name");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn rename_allows_long_names_like_ts_manual_arg() {
        let mut context = temp_context("long");
        let transcript_path = context.workspace_root.join("session.jsonl");
        fs::write(
            &transcript_path,
            r#"{"type":"user","sessionId":"22222222-2222-4222-8222-222222222222","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        let long_name = "a".repeat(150);

        let output = render_rename(&mut context, &long_name).unwrap();

        assert_eq!(output, "messages.sessionRenamedTo");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn rename_uses_injected_session_id_for_empty_transcript_like_ts_get_session_id() {
        let mut context = temp_context("injected-session");
        let transcript_path = context.workspace_root.join("empty-session.jsonl");
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.to_string_lossy().to_string(),
        );
        context.config.insert(
            "currentSessionId".to_string(),
            "33333333-3333-4333-8333-333333333333".to_string(),
        );

        let output = render_rename(&mut context, "Empty Session").unwrap();

        assert_eq!(output, "messages.sessionRenamedTo");
        let rows = poem_session::private_storage::read_to_string(&transcript_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["type"], "custom-title");
        assert_eq!(rows[0]["sessionId"], "33333333-3333-4333-8333-333333333333");
        assert_eq!(rows[1]["type"], "agent-name");
        assert_eq!(rows[1]["sessionId"], "33333333-3333-4333-8333-333333333333");
        let _ = fs::remove_dir_all(&context.workspace_root);
    }
}
