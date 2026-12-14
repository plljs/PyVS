//! Opt-in, background startup of bundled MemOS dependencies.
use poem_config::memos_local_services::MemosLocalServicesSettings;
use serde::Serialize;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
struct ManagerState {
    applied: MemosLocalServicesSettings,
    owns_services: bool,
    phase: String,
    error: Option<String>,
}
static STATE: OnceLock<Mutex<ManagerState>> = OnceLock::new();
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
fn state() -> &'static Mutex<ManagerState> {
    STATE.get_or_init(|| Mutex::new(ManagerState::default()))
}
fn data_root() -> PathBuf {
    poem_config::memos_local_services::data_root()
}

fn bundle_root() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let adjacent = executable.parent()?.to_path_buf();
    if adjacent.join("memos-local-services.ps1").is_file() {
        return Some(adjacent);
    }
    #[cfg(debug_assertions)]
    {
        let development = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../dist");
        if development.join("memos-local-services.ps1").is_file() {
            return Some(development);
        }
    }
    None
}

fn run_script(action: &str, settings: &MemosLocalServicesSettings) -> Result<(), String> {
    let root = bundle_root().ok_or(poem_i18n::t("gui.text.4512ec8880ca"))?;
    let logs = data_root();
    std::fs::create_dir_all(&logs).map_err(|error| error.to_string())?;
    let log = std::fs::File::create(logs.join(format!("manager-{action}.log")))
        .map_err(|error| error.to_string())?;
    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(root.join("memos-local-services.ps1"))
        .arg("-Action")
        .arg(action)
        .arg("-Root")
        .arg(root.join("services"))
        .arg("-DataRoot")
        .arg(&logs)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            log.try_clone().map_err(|error| error.to_string())?,
        ))
        .stderr(Stdio::from(log));
    if action == "start" {
        for name in settings.selected_services() {
            command.arg(match name {
                "redis" => "-Redis",
                "postgres" => "-Postgres",
                "neo4j" => "-Neo4j",
                "rabbitmq" => "-RabbitMq",
                "qdrant" => "-Qdrant",
                _ => unreachable!(),
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(if action == "start" { 240 } else { 60 });
    loop {
        let status = match child.try_wait() {
            Ok(status) => status,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        };
        match status {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(poem_i18n::t_with_params(
                    "gui.text.5e86f5cfbc65",
                    &[
                        ("p0", &format!("{action}")),
                        ("p1", &format!("{status}")),
                        (
                            "p2",
                            &format!("{}", logs.join(format!("manager-{action}.log")).display()),
                        ),
                    ],
                ));
            }
            None => {}
        }
        if Instant::now() >= deadline
            || (action == "start" && SHUTTING_DOWN.load(Ordering::Acquire))
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(poem_i18n::t_with_params(
                "gui.text.e4bc8e09c2cf",
                &[("p0", &format!("{action}"))],
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(crate) fn start() {
    let settings = match crate::commands::config::read_global_local_services() {
        Ok(config) => config,
        Err(error) => {
            let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
            state.phase = "failed".into();
            state.error = Some(error);
            return;
        }
    };
    let disabled_by_environment =
        std::env::var("POEMAI_LOCAL_SERVICES").ok().as_deref() == Some("0");
    if settings
        .startup_services(disabled_by_environment)
        .is_empty()
    {
        if disabled_by_environment && !settings.selected_services().is_empty() {
            let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
            state.phase = "disabled_by_environment".into();
            state.error = Some(poem_i18n::t("gui.text.55b3ccadd593").into());
        }
        return;
    }
    if let Err(error) = settings.validate() {
        state()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .error = Some(error);
        return;
    }
    {
        let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
        state.phase = "starting".into();
    }
    if let Err(error) = std::thread::Builder::new()
        .name("memos-local-services".into())
        .spawn(move || {
            // 脚本最长要跑数分钟：只在读写状态时短暂持锁，不能在持锁状态下运行脚本，
            // 否则设置页、退出流程等任何读取这个状态的地方都会被卡住。
            {
                let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
                if SHUTTING_DOWN.load(Ordering::Acquire) {
                    state.phase = "stopped".into();
                    return;
                }
                state.applied = settings.clone();
                // Mark the attempted launch for cleanup even if health checks fail.
                state.owns_services = true;
            }
            let started = run_script("start", &settings);
            // 启动脚本运行期间不持锁，所以退出流程（`stop`）可能已经接管并停掉了服务：
            // 此时不能再把状态改回 running/failed，也不能再触发一次 stop 脚本。
            if SHUTTING_DOWN.load(Ordering::Acquire) {
                return;
            }
            match started {
                Ok(()) => {
                    let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
                    state.phase = "running".into();
                    state.error = None;
                }
                Err(error) => {
                    eprintln!("[memos-local] {error}");
                    {
                        let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
                        state.phase = "failed".into();
                        state.error = Some(error);
                    }
                    if run_script("stop", &settings).is_ok() {
                        state()
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .owns_services = false;
                    }
                }
            }
        })
    {
        let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
        state.phase = "failed".into();
        state.error = Some(error.to_string());
    }
}

pub(crate) fn stop() {
    SHUTTING_DOWN.store(true, Ordering::Release);
    let mut state = state().lock().unwrap_or_else(|error| error.into_inner());
    // No startup means no shutdown script and no interference with other services.
    if state.owns_services {
        match run_script("stop", &state.applied) {
            Ok(()) => {
                state.owns_services = false;
                state.phase = "stopped".into();
            }
            Err(error) => {
                eprintln!("[memos-local] {error}");
                state.error = Some(error);
            }
        }
    }
}

#[derive(Serialize)]
pub struct DependencyStatus {
    name: &'static str,
    path: String,
    available: bool,
    running: bool,
}
#[derive(Serialize)]
pub struct LocalServicesStatus {
    phase: String,
    error: Option<String>,
    restart_required: bool,
    dependencies: Vec<DependencyStatus>,
}

#[tauri::command]
pub async fn get_memos_local_services_status() -> Result<LocalServicesStatus, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let settings = crate::commands::config::read_global_local_services()?;
        let state = match state().try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::WouldBlock) => {
                return Ok(LocalServicesStatus {
                    phase: "starting".into(),
                    error: None,
                    restart_required: false,
                    dependencies: Vec::new(),
                });
            }
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
        };
        let root = bundle_root()
            .map(|root| root.join("services"))
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|path| path.parent().map(|parent| parent.join("services")))
                    .unwrap_or_default()
            });
        let local = if state.owns_services {
            poem_services::local_services::load_local_config(
                data_root().join("memos-local-config.json"),
            )
            .ok()
        } else {
            None
        };
        let running = |name: &str| {
            local
                .as_ref()
                .and_then(|local| local.services.get(name))
                .is_some_and(|entry| {
                    entry.healthy
                        && poem_services::local_services::is_live_loopback_endpoint(
                            &entry.host,
                            entry.port,
                        )
                })
        };
        let dependencies = [
            ("erlang", "bin/erl.exe"),
            ("java", "bin/java.exe"),
            ("neo4j", "bin/neo4j.ps1"),
            ("postgres", "bin/pg_ctl.exe"),
            ("qdrant", "qdrant.exe"),
            ("rabbitmq", "sbin/rabbitmq-server.bat"),
            ("redis", "redis-server.exe"),
        ]
        .into_iter()
        .map(|(name, executable)| DependencyStatus {
            name,
            path: root.join(name).display().to_string(),
            available: root.join(name).join(executable).is_file(),
            running: match name {
                "java" => running("neo4j"),
                "erlang" => running("rabbitmq"),
                _ => running(name),
            },
        })
        .collect();
        Ok(LocalServicesStatus {
            phase: if state.phase.is_empty() {
                "disabled".into()
            } else {
                state.phase.clone()
            },
            error: state.error.clone(),
            restart_required: state.applied != settings
                || (state.phase == "failed" && !settings.selected_services().is_empty()),
            dependencies,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}
