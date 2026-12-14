use crate::CliError;
use poem_i18n::{t, t_with_params};
use poem_mcp::{
    FnElicitationResponder, IDE_MCP_SERVER_NAME, IdeDiffOpenRequest, McpElicitationHandler,
    McpServerManager, NoopElicitationHookRuntime, connected_ide_client_summary,
    ide_close_tab_request, ide_open_diff_request, ide_server_has_diff_tools,
    parse_ide_tool_result_response, wsl_path_to_windows_ide_path,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static IDE_DIFF_RPC_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedIdeDiffOpenRequest {
    pub request: IdeDiffOpenRequest,
    pub file_path: String,
    pub local_path: PathBuf,
    pub old_content: String,
    pub proposed_content: String,
    pub tab_name: String,
}

pub fn prepare_permission_ide_diff_open_request(
    tool_name: &str,
    parameters: &serde_json::Value,
    workspace_root: &Path,
    unique_suffix: &str,
    to_ide_path: impl Fn(&str) -> String,
) -> Result<PreparedIdeDiffOpenRequest, CliError> {
    let normalized_tool = tool_name.trim().to_ascii_lowercase();
    if !matches!(normalized_tool.as_str(), "edit" | "write") {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.toolNotIdeDiffEditable",
                &[("tool_name", &tool_name.to_string())],
            ),
        });
    }
    let object = parameters.as_object().ok_or_else(|| CliError::Config {
        reason: t("cli.fileEditPermissionMustBeJsonObject").to_string(),
    })?;
    let file_path = object
        .get("file_path")
        .or_else(|| object.get("filePath"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| CliError::Config {
            reason: t("cli.fileEditPermissionMissingFilePath").to_string(),
        })?
        .to_string();
    if file_path.to_ascii_lowercase().ends_with(".ipynb") {
        return Err(CliError::Config {
            reason: t("cli.notebookEditMustUseDedicatedApproval").to_string(),
        });
    }
    let local_path = expand_permission_path(&file_path, workspace_root);
    let old_content = match std::fs::read_to_string(&local_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.readIdeDiffOriginalFailed",
                    &[
                        ("path", &local_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            });
        }
    };
    let proposed_content = match normalized_tool.as_str() {
        "write" => required_string(object, &["content"], "Write.content")?.to_string(),
        "edit" => {
            let old_string =
                required_string(object, &["old_string", "oldString"], "Edit.old_string")?;
            if old_string.is_empty() {
                return Err(CliError::Config {
                    reason: t("cli.editOldStringCannotBeEmpty").to_string(),
                });
            }
            let new_string =
                required_string(object, &["new_string", "newString"], "Edit.new_string")?;
            let replace_all = object
                .get("replace_all")
                .or_else(|| object.get("replaceAll"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if !old_content.contains(old_string) {
                return Err(CliError::Config {
                    reason: t("cli.editOldStringStaleRejectDiff").to_string(),
                });
            }
            if replace_all {
                old_content.replace(old_string, new_string)
            } else {
                old_content.replacen(old_string, new_string, 1)
            }
        }
        other => {
            return Err(CliError::Config {
                reason: t_with_params("cli.ideDiffOperationNotSupported", &[("op", other)]),
            });
        }
    };
    let basename = local_path
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("untitled");
    let suffix = unique_suffix.trim();
    if suffix.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.ideDiffUniqueSuffixCannotBeEmpty").to_string(),
        });
    }
    let tab_name = format!("✻ [Poem Code] {basename} ({suffix}) ⧉");
    let local_path_string = local_path.to_string_lossy().to_string();
    let ide_path = to_ide_path(&local_path_string);
    if ide_path.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.idePathConversionReturnedEmpty").to_string(),
        });
    }
    Ok(PreparedIdeDiffOpenRequest {
        request: IdeDiffOpenRequest::new(
            ide_path.clone(),
            ide_path,
            proposed_content.clone(),
            tab_name.clone(),
        ),
        file_path,
        local_path,
        old_content,
        proposed_content,
        tab_name,
    })
}

fn required_string<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
    label: &str,
) -> Result<&'a str, CliError> {
    keys.iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .ok_or_else(|| CliError::Config {
            reason: t_with_params(
                "cli.fileEditPermissionMissingStringField",
                &[("label", label)],
            ),
        })
}

fn expand_permission_path(file_path: &str, workspace_root: &Path) -> PathBuf {
    let expanded = if file_path == "~" {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from(file_path))
    } else if let Some(rest) = file_path
        .strip_prefix("~/")
        .or_else(|| file_path.strip_prefix("~\\"))
    {
        dirs::home_dir()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(file_path))
    } else {
        PathBuf::from(file_path)
    };
    if expanded.is_absolute() {
        expanded
    } else {
        workspace_root.join(expanded)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeDiffRuntimeStatus {
    pub connected: bool,
    pub ide_name: Option<String>,
    pub has_open_diff_tool: bool,
    pub has_close_tab_tool: bool,
}

#[derive(Clone)]
pub struct McpIdeDiffRpcClient {
    manager: Arc<Mutex<McpServerManager>>,
    terminal_command: Option<String>,
}

impl std::fmt::Debug for McpIdeDiffRpcClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpIdeDiffRpcClient")
            .field("terminal_command", &self.terminal_command)
            .finish_non_exhaustive()
    }
}

impl McpIdeDiffRpcClient {
    pub fn new(manager: Arc<Mutex<McpServerManager>>, terminal_command: Option<String>) -> Self {
        Self {
            manager,
            terminal_command,
        }
    }

    pub fn status(&self) -> IdeDiffRuntimeStatus {
        let manager = self
            .manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match connected_ide_client_summary(&manager, self.terminal_command.as_deref()) {
            Some(summary) => IdeDiffRuntimeStatus {
                connected: true,
                ide_name: Some(summary.display_name),
                has_open_diff_tool: summary.has_open_diff_tool,
                has_close_tab_tool: summary.has_close_tab_tool,
            },
            None => IdeDiffRuntimeStatus {
                connected: false,
                ide_name: None,
                has_open_diff_tool: false,
                has_close_tab_tool: false,
            },
        }
    }

    pub fn ide_name(&self) -> Option<String> {
        self.status().ide_name
    }

    pub fn to_ide_path(&self, local_path: &str) -> String {
        let manager = self
            .manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(server) = manager.get_server(IDE_MCP_SERVER_NAME) else {
            return local_path.to_string();
        };
        if cfg!(target_os = "linux")
            && std::env::var_os("WSL_DISTRO_NAME").is_some()
            && poem_mcp::ide_server_running_in_windows(server)
        {
            return wsl_path_to_windows_ide_path(local_path);
        }
        local_path.to_string()
    }

    pub fn open_diff(&self, request: IdeDiffOpenRequest) -> Result<serde_json::Value, CliError> {
        let mut manager = self
            .manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let server =
            manager
                .get_server_mut(IDE_MCP_SERVER_NAME)
                .ok_or_else(|| CliError::Config {
                    reason: t("cli.ideMcpServerNotConnected").to_string(),
                })?;
        if !server.config.enabled || !server.is_connected() {
            return Err(CliError::Config {
                reason: t("cli.ideMcpServerCurrentlyUnavailable").to_string(),
            });
        }
        if !ide_server_has_diff_tools(server) {
            return Err(CliError::Config {
                reason: t("cli.ideMcpServerMissingDiffTools").to_string(),
            });
        }
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(|_| Ok(poem_mcp::ElicitationResult::cancel())),
            NoopElicitationHookRuntime,
        );
        let response = server
            .send_jsonrpc_request_with_elicitation_dispatch(
                ide_open_diff_request(Self::next_request_id("ide-open-diff"), request),
                &mut handler,
            )
            .map_err(|error| CliError::Config {
                reason: t_with_params("cli.ideOpenDiffRpcFailed", &[("error", &error.to_string())]),
            })?;
        parse_ide_tool_result_response(&response).ok_or_else(|| CliError::Config {
            reason: t("cli.ideOpenDiffRpcNoValidContent").to_string(),
        })
    }

    pub fn close_tab(&self, tab_name: &str) -> Result<(), CliError> {
        if tab_name.trim().is_empty() {
            return Err(CliError::Config {
                reason: t("cli.ideDiffTabNameCannotBeEmpty").to_string(),
            });
        }
        let mut manager = self
            .manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let server =
            manager
                .get_server_mut(IDE_MCP_SERVER_NAME)
                .ok_or_else(|| CliError::Config {
                    reason: t("cli.ideMcpServerNotConnected").to_string(),
                })?;
        if !server.config.enabled || !server.is_connected() {
            return Err(CliError::Config {
                reason: t("cli.ideMcpServerCurrentlyUnavailable").to_string(),
            });
        }
        if !ide_server_has_diff_tools(server) {
            return Err(CliError::Config {
                reason: t("cli.ideMcpServerMissingDiffTools").to_string(),
            });
        }
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(|_| Ok(poem_mcp::ElicitationResult::cancel())),
            NoopElicitationHookRuntime,
        );
        server
            .send_jsonrpc_request_with_elicitation_dispatch(
                ide_close_tab_request(Self::next_request_id("ide-close-tab"), tab_name),
                &mut handler,
            )
            .map_err(|error| CliError::Config {
                reason: t_with_params("cli.ideCloseTabRpcFailed", &[("error", &error.to_string())]),
            })?;
        Ok(())
    }

    fn next_request_id(prefix: &str) -> String {
        let sequence = IDE_DIFF_RPC_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{sequence}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn find_python_command() -> Option<String> {
        ["python", "python3", "py"].into_iter().find_map(|command| {
            Command::new(command)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
                .filter(|status| status.success())
                .map(|_| command.to_string())
        })
    }

    fn write_stdio_ide_server(log_path: &std::path::Path) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "poem-shared-ide-diff-{}-{}.py",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        let log_path = log_path.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            &path,
            format!(
                r#"
import json
import sys

sys.stdin.reconfigure(encoding="utf-8")
sys.stdout.reconfigure(encoding="utf-8")
LOG_PATH = r"{log_path}"

for line in sys.stdin:
    request = json.loads(line)
    # 通知（如 notifications/initialized）没有 id，JSON-RPC 规定不能回复。
    if "id" not in request:
        continue
    # 日志只记录真正的工具调用；握手（initialize）不记，测试断言的是工具调用次数。
    if request.get("method") != "initialize":
        with open(LOG_PATH, "a", encoding="utf-8") as log:
            log.write(json.dumps(request, ensure_ascii=False) + "\n")
    params = request.get("params") or {{}}
    name = params.get("name")
    arguments = params.get("arguments") or {{}}
    if request.get("method") == "initialize":
        # 真实 MCP 握手：客户端要求 initialize 响应带 protocolVersion。
        result = {{
            "protocolVersion": "2025-06-18",
            "capabilities": {{"tools": {{}}}},
            "serverInfo": {{"name": "ide-diff-fixture", "version": "1.0.0"}}
        }}
    elif name == "openDiff":
        result = {{"content": [
            {{"type": "text", "text": "FILE_SAVED"}},
            {{"type": "text", "text": arguments.get("new_file_contents", "") + "saved\n"}}
        ]}}
    elif name == "close_tab":
        result = {{"content": [{{"type": "text", "text": "TAB_CLOSED"}}]}}
    else:
        result = {{"content": [{{"type": "text", "text": "UNKNOWN"}}]}}
    print(json.dumps({{"jsonrpc": "2.0", "id": request["id"], "result": result}}), flush=True)
"#
            ),
        )
        .expect("write IDE fixture");
        path
    }

    #[test]
    fn shared_ide_diff_client_executes_real_open_and_close_rpc() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let root = std::env::temp_dir().join(format!(
            "poem-shared-ide-diff-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create IDE fixture root");
        let log_path = root.join("rpc.jsonl");
        let script_path = write_stdio_ide_server(&log_path);
        let mut manager = McpServerManager::new();
        assert!(
            manager.add_server(
                poem_mcp::McpServerConfig::stdio(IDE_MCP_SERVER_NAME, python)
                    .with_args(vec![script_path.to_string_lossy().to_string()])
                    .with_env("ideName", "VS Code")
            )
        );
        {
            let server = manager
                .get_server_mut(IDE_MCP_SERVER_NAME)
                .expect("IDE server");
            server.connect().expect("connect IDE fixture");
            server.add_tool("openDiff");
            server.add_tool("close_tab");
        }
        let manager = Arc::new(Mutex::new(manager));
        let client = McpIdeDiffRpcClient::new(manager.clone(), None);
        let status = client.status();
        assert!(status.connected);
        assert_eq!(status.ide_name.as_deref(), Some("VS Code"));
        assert!(status.has_open_diff_tool);
        assert!(status.has_close_tab_tool);

        let result = client
            .open_diff(IdeDiffOpenRequest::new(
                "src/main.rs",
                "src/main.rs",
                "fn main() {}\n",
                "Poem diff",
            ))
            .expect("open IDE diff");
        assert_eq!(result[0]["text"], "FILE_SAVED");
        assert_eq!(result[1]["text"], "fn main() {}\nsaved\n");
        client.close_tab("Poem diff").expect("close IDE tab");

        let requests = fs::read_to_string(&log_path)
            .expect("read IDE RPC log")
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("request JSON"))
            .collect::<Vec<_>>();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["params"]["name"], "openDiff");
        assert_eq!(requests[1]["params"]["name"], "close_tab");

        if let Ok(mut manager) = manager.lock() {
            let _ = manager
                .get_server_mut(IDE_MCP_SERVER_NAME)
                .expect("IDE server")
                .disconnect();
        }
        let _ = fs::remove_file(script_path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn permission_ide_diff_preparation_uses_server_side_write_parameters() {
        let root = std::env::temp_dir().join(format!(
            "poem-ide-diff-permission-write-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create test root");
        let prepared = prepare_permission_ide_diff_open_request(
            "Write",
            &serde_json::json!({
                "file_path": "nested/example.rs",
                "content": "fn revised() {}\n"
            }),
            &root,
            "request-1",
            |path| format!("IDE::{path}"),
        )
        .expect("prepare write IDE diff");

        assert_eq!(prepared.file_path, "nested/example.rs");
        assert_eq!(prepared.old_content, "");
        assert_eq!(prepared.proposed_content, "fn revised() {}\n");
        assert!(prepared.request.old_file_path.starts_with("IDE::"));
        assert_eq!(prepared.request.new_file_contents, "fn revised() {}\n");
        assert!(prepared.tab_name.contains("example.rs"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn permission_ide_diff_preparation_rejects_stale_edit_and_non_file_tools() {
        let root = std::env::temp_dir().join(format!(
            "poem-ide-diff-permission-reject-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create test root");
        fs::write(root.join("example.rs"), "current\n").expect("write fixture");

        let stale = prepare_permission_ide_diff_open_request(
            "Edit",
            &serde_json::json!({
                "file_path": "example.rs",
                "old_string": "outdated\n",
                "new_string": "new\n"
            }),
            &root,
            "request-2",
            str::to_string,
        )
        .expect_err("stale edit must be rejected");
        assert!(matches!(stale, CliError::Config { .. }));

        let non_file = prepare_permission_ide_diff_open_request(
            "PowerShell",
            &serde_json::json!({ "command": "Get-ChildItem" }),
            &root,
            "request-3",
            str::to_string,
        )
        .expect_err("non-file tool must be rejected");
        assert!(matches!(non_file, CliError::Config { .. }));
        let _ = fs::remove_dir_all(root);
    }
}
