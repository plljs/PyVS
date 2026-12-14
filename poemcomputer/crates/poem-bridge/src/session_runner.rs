//! 用于管理桥接子进程的会话运行器。
//!
//! 管理执行桥接会话的 CLI 子进程生命周期。

use crate::config::{BridgeConfig, SpawnMode};
use crate::error::{BridgeError, BridgeResult};
use crate::types::{RemoteCredentials, SessionActivity, SessionDoneStatus, tool_verb};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, broadcast, mpsc};

/// 会话生成器工厂。
pub struct SessionSpawner {
    config: BridgeConfig,
    script_args: Vec<String>,
    env: std::collections::HashMap<String, String>,
}

impl SessionSpawner {
    /// 创建新的会话生成器。
    pub fn new(config: BridgeConfig) -> Self {
        Self {
            config,
            script_args: std::env::args().skip(1).collect(),
            env: std::collections::HashMap::new(),
        }
    }

    /// 设置脚本参数。
    pub fn with_script_args(mut self, args: Vec<String>) -> Self {
        self.script_args = args;
        self
    }

    /// 添加环境变量。
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// 创建新会话。
    pub async fn spawn(&self, opts: SpawnOptions) -> BridgeResult<SessionHandle> {
        let dir = match self.config.spawn_mode {
            SpawnMode::SingleSession => self.config.dir.clone(),
            SpawnMode::Worktree => {
                // 创建工作树目录
                let worktree_dir = self
                    .config
                    .dir
                    .join(".poem-worktrees")
                    .join(&opts.session_id);
                tokio::fs::create_dir_all(&worktree_dir)
                    .await
                    .map_err(|e| {
                        BridgeError::SessionRunner(format!("Failed to create worktree: {}", e))
                    })?;
                worktree_dir
            }
            SpawnMode::SameDir => self.config.dir.clone(),
        };

        // 构建命令参数
        let mut args = vec![
            "--print".to_string(),
            "--sdk-url".to_string(),
            opts.sdk_url.clone(),
            "--session-id".to_string(),
            opts.session_id.clone(),
            "--input-format".to_string(),
            "stream-json".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--replay-user-messages".to_string(),
        ];

        args.extend(self.script_args.clone());

        if self.config.verbose {
            args.push("--verbose".to_string());
        }

        if let Some(ref debug_file) = self.config.debug_file {
            args.push("--debug-file".to_string());
            args.push(debug_file.to_string_lossy().to_string());
        }

        if let Some(ref mode) = self.config.permission_mode {
            args.push("--permission-mode".to_string());
            args.push(mode.clone());
        }

        // 构建环境
        let mut env = std::collections::HashMap::new();
        for (key, value) in &self.env {
            env.insert(key.clone(), value.clone());
        }

        // 桥接专用环境
        env.insert(
            "POEM_CODE_ENVIRONMENT_KIND".to_string(),
            "bridge".to_string(),
        );
        env.insert(
            "POEM_CODE_SESSION_ACCESS_TOKEN".to_string(),
            opts.access_token.clone(),
        );
        env.insert(
            "POEM_CODE_POST_FOR_SESSION_INGRESS_V2".to_string(),
            "1".to_string(),
        );

        if opts.use_ccr_v2 {
            env.insert("POEM_CODE_USE_CCR_V2".to_string(), "1".to_string());
        }

        if let Some(epoch) = opts.worker_epoch {
            env.insert("POEM_CODE_WORKER_EPOCH".to_string(), epoch.to_string());
        }

        // 从桥接中移除 OAuth 令牌（子进程应使用会话令牌）
        env.remove("POEM_CODE_OAUTH_TOKEN");

        // 创建子进程
        let binary = std::env::current_exe()
            .map_err(|e| BridgeError::SessionRunner(format!("Failed to get current exe: {}", e)))?;

        let mut child = Command::new(&binary)
            .args(&args)
            .current_dir(&dir)
            .envs(&env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| BridgeError::SessionRunner(format!("Failed to spawn child: {}", e)))?;

        // 获取标准输入、标准输出和标准错误
        let stdin = child.stdin.take().ok_or_else(|| {
            BridgeError::SessionRunner("spawned child did not expose piped stdin".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            BridgeError::SessionRunner("spawned child did not expose piped stdout".to_string())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            BridgeError::SessionRunner("spawned child did not expose piped stderr".to_string())
        })?;

        // 创建通道
        let (done_tx, done_rx) = mpsc::channel(1);
        let (activity_tx, _) = broadcast::channel(100);

        let session_id = opts.session_id.clone();
        let access_token = opts.access_token.clone();

        // 创建标准输出读取任务
        let stdout_reader = BufReader::new(stdout);
        let activity_tx_clone = activity_tx.clone();
        let activities: Arc<Mutex<Vec<SessionActivity>>> = Arc::new(Mutex::new(Vec::new()));
        let activities_clone = activities.clone();

        tokio::spawn(async move {
            let mut lines = stdout_reader.lines();
            while let Some(line) = lines.next_line().await.ok().flatten() {
                // 解析 NDJSON
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) {
                    // 提取活动信息
                    if let Some(activity) = extract_activity(&value) {
                        let _ = activity_tx_clone.send(activity.clone());
                        activities_clone.lock().await.push(activity);
                    }

                    // 检查是否完成
                    if value.get("type").and_then(|t| t.as_str()) == Some("result") {
                        let success = value
                            .get("success")
                            .and_then(|s| s.as_bool())
                            .unwrap_or(false);
                        let _ = done_tx.send(if success {
                            SessionDoneStatus::Completed
                        } else {
                            SessionDoneStatus::Failed
                        });
                        break;
                    }
                }
            }
        });

        // 创建标准错误读取任务
        let stderr_reader = BufReader::new(stderr);
        let last_stderr: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let last_stderr_clone = last_stderr.clone();

        tokio::spawn(async move {
            let mut lines = stderr_reader.lines();
            while let Some(line) = lines.next_line().await.ok().flatten() {
                tracing::debug!("Child stderr: {}", line);
                last_stderr_clone.lock().await.push(line);
            }
        });

        Ok(SessionHandle {
            session_id,
            child: Arc::new(Mutex::new(child)),
            stdin: Arc::new(Mutex::new(stdin)),
            done: done_rx,
            activity_receiver: activity_tx.subscribe(),
            activities,
            current_activity: Arc::new(Mutex::new(None)),
            access_token: Arc::new(Mutex::new(access_token)),
            last_stderr,
        })
    }
}

/// 创建选项。
#[derive(Debug, Clone)]
pub struct SpawnOptions {
    /// 会话 ID。
    pub session_id: String,
    /// 用于入口的 SDK URL。
    pub sdk_url: String,
    /// 访问令牌。
    pub access_token: String,
    /// 使用 CCR v2。
    pub use_ccr_v2: bool,
    /// 工作器纪元。
    pub worker_epoch: Option<u64>,
}

impl SpawnOptions {
    /// 创建新的创建选项。
    pub fn new(session_id: impl Into<String>, credentials: &RemoteCredentials) -> Self {
        Self {
            session_id: session_id.into(),
            sdk_url: credentials.api_base_url.clone(),
            access_token: credentials.worker_jwt.clone(),
            use_ccr_v2: true,
            worker_epoch: Some(credentials.worker_epoch),
        }
    }
}

/// 用于管理子进程的会话句柄。
pub struct SessionHandle {
    /// 会话 ID。
    pub session_id: String,
    /// 子进程。
    child: Arc<Mutex<Child>>,
    /// 用于发送消息的标准输入。
    stdin: Arc<Mutex<ChildStdin>>,
    /// 完成信号接收器。
    pub done: mpsc::Receiver<SessionDoneStatus>,
    /// 活动广播接收器。
    activity_receiver: broadcast::Receiver<SessionActivity>,
    /// 活动历史。
    activities: Arc<Mutex<Vec<SessionActivity>>>,
    /// 当前活动。
    current_activity: Arc<Mutex<Option<SessionActivity>>>,
    /// 访问令牌（可更新）。
    access_token: Arc<Mutex<String>>,
    /// 最近的标准错误行。
    last_stderr: Arc<Mutex<Vec<String>>>,
}

impl SessionHandle {
    /// 等待会话完成。
    pub async fn wait_done(&mut self) -> SessionDoneStatus {
        self.done.recv().await.unwrap_or(SessionDoneStatus::Failed)
    }

    /// 优雅地终止会话。
    pub async fn terminate(&self) -> BridgeResult<()> {
        let mut child = self.child.lock().await;
        child
            .start_kill()
            .map_err(|e| BridgeError::SessionRunner(format!("Failed to kill child: {}", e)))?;
        Ok(())
    }

    /// 强制终止会话。
    pub async fn force_kill(&self) -> BridgeResult<()> {
        let mut child = self.child.lock().await;
        child
            .kill()
            .await
            .map_err(|e| BridgeError::SessionRunner(format!("Failed to kill child: {}", e)))?;
        Ok(())
    }

    /// 获取当前活动。
    pub async fn current_activity(&self) -> Option<SessionActivity> {
        self.current_activity.lock().await.clone()
    }

    /// 获取活动历史。
    pub async fn activities(&self) -> Vec<SessionActivity> {
        self.activities.lock().await.clone()
    }

    /// 获取最近的标准错误。
    pub async fn last_stderr(&self) -> Vec<String> {
        self.last_stderr.lock().await.clone()
    }

    /// 获取访问令牌。
    pub async fn access_token(&self) -> String {
        self.access_token.lock().await.clone()
    }

    /// 写入标准输入。
    pub async fn write_stdin(&self, data: &str) -> BridgeResult<()> {
        use tokio::io::AsyncWriteExt;
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(data.as_bytes())
            .await
            .map_err(|e| BridgeError::SessionRunner(format!("Stdin write failed: {}", e)))?;
        stdin.write_all(b"\n").await.map_err(|e| {
            BridgeError::SessionRunner(format!("Stdin newline write failed: {}", e))
        })?;
        Ok(())
    }

    /// 通过标准输入更新访问令牌。
    pub async fn update_access_token(&self, token: impl Into<String>) -> BridgeResult<()> {
        let token = token.into();
        let message = serde_json::json!({
            "type": "update_environment_variables",
            "variables": {
                "POEM_CODE_SESSION_ACCESS_TOKEN": token.clone()
            }
        });
        let encoded = serde_json::to_string(&message).map_err(|error| {
            BridgeError::SessionRunner(format!("Access token update serialization failed: {error}"))
        })?;
        self.write_stdin(&encoded).await?;
        *self.access_token.lock().await = token;
        Ok(())
    }

    /// 订阅活动事件。
    pub fn subscribe_activities(&self) -> broadcast::Receiver<SessionActivity> {
        self.activity_receiver.resubscribe()
    }
}

/// 从 NDJSON 输出中提取活动信息。
pub fn extract_activity(value: &serde_json::Value) -> Option<SessionActivity> {
    let type_str = value.get("type").and_then(|t| t.as_str())?;

    match type_str {
        "assistant" => {
            // 查找 tool_use 块
            if let Some(content) = value.get("content").and_then(|c| c.as_array()) {
                for block in content {
                    if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                        let tool = block.get("name").and_then(|n| n.as_str())?;
                        let verb = tool_verb(tool);
                        return Some(SessionActivity::ToolStart {
                            tool: tool.to_string(),
                            summary: format!("{}...", verb),
                            timestamp: chrono::Utc::now().timestamp_millis(),
                        });
                    }
                }
            }
            // 文本块
            if let Some(content) = value.get("content").and_then(|c| c.as_array()) {
                for block in content {
                    if block.get("type").and_then(|t| t.as_str()) == Some("text") {
                        let text = block.get("text").and_then(|t| t.as_str())?;
                        let preview = text.chars().take(50).collect::<String>();
                        return Some(SessionActivity::Text {
                            preview,
                            timestamp: chrono::Utc::now().timestamp_millis(),
                        });
                    }
                }
            }
            None
        }
        "result" => {
            let success = value.get("success").and_then(|s| s.as_bool())?;
            Some(SessionActivity::Result {
                success,
                summary: if success { "Completed" } else { "Failed" }.to_string(),
                timestamp: chrono::Utc::now().timestamp_millis(),
            })
        }
        "error" => {
            let message = value
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("Unknown error");
            Some(SessionActivity::Error {
                message: message.to_string(),
                timestamp: chrono::Utc::now().timestamp_millis(),
            })
        }
        _ => None,
    }
}

/// 根据桥接配置创建会话生成器。
pub fn create_session_spawner(config: BridgeConfig) -> SessionSpawner {
    SessionSpawner::new(config)
}
