//! Interpreter readiness is distinct from backend API/policy availability.
use crate::ShellKind;
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const CACHE_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq, Eq)]
struct ProbeKey {
    program: PathBuf,
    args: Vec<String>,
    path: Option<OsString>,
    system_root: Option<OsString>,
}

struct CachedProbe {
    key: ProbeKey,
    checked_at: Instant,
    available: bool,
}

pub(crate) fn default_shell_available() -> bool {
    ShellKind::System.try_sandbox_program_and_args("").is_some()
}

pub(crate) fn interpreter_available(program: &std::path::Path, prefix: &[&str]) -> bool {
    let mut args: Vec<String> = prefix.iter().map(|arg| (*arg).to_owned()).collect();
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    if name.eq_ignore_ascii_case("powershell") || name.eq_ignore_ascii_case("pwsh") {
        if let Some(index) = args
            .iter()
            .position(|arg| arg.eq_ignore_ascii_case("-Command"))
        {
            args.insert(index, "-Mta".into());
        }
    }
    args.push("exit 0".into());
    let key = ProbeKey {
        program: program.to_path_buf(),
        args,
        path: std::env::var_os("PATH"),
        system_root: std::env::var_os("SystemRoot"),
    };
    static CACHE: OnceLock<Mutex<Vec<CachedProbe>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    cached_probe(&mut cache, key, |key| {
        poem_sandbox::windows_backend::WindowsJobObjectBackend::new()
            .probe_command_runtime(&key.program.to_string_lossy(), &key.args)
    })
}

fn cached_probe(
    cache: &mut Vec<CachedProbe>,
    key: ProbeKey,
    probe: impl FnOnce(&ProbeKey) -> Result<(), poem_sandbox::SandboxError>,
) -> bool {
    cache.retain(|previous| previous.checked_at.elapsed() < CACHE_LIFETIME);
    if let Some(previous) = cache.iter().find(|previous| previous.key == key) {
        return previous.available;
    }
    let result = probe(&key);
    if let Err(error) = &result {
        tracing::debug!(program = %key.program.display(), %error,
            "sandbox interpreter unavailable; other compatible candidates may still work");
    }
    let available = result.is_ok();
    // Keep failures alongside successful alternatives. Otherwise alternating
    // between PowerShell and CMD reprobes the same broken CLR on every read.
    if cache.len() >= 32 {
        cache.remove(0);
    }
    cache.push(CachedProbe {
        key,
        checked_at: Instant::now(),
        available,
    });
    available
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> ProbeKey {
        ProbeKey {
            program: "powershell.exe".into(),
            args: vec!["exit 0".into()],
            path: Some("C:\\Windows".into()),
            system_root: Some("C:\\Windows".into()),
        }
    }

    #[test]
    fn failed_startup_is_cached_and_retried_after_expiration() {
        let mut cache = Vec::new();
        assert!(!cached_probe(&mut cache, key(), |_| Err(
            poem_sandbox::SandboxError::BackendNotAvailable("CLR access denied".into())
        )));
        assert!(!cached_probe(&mut cache, key(), |_| panic!(
            "must reuse cached failure"
        )));
        cache[0].checked_at = Instant::now() - CACHE_LIFETIME;
        assert!(cached_probe(&mut cache, key(), |_| Ok(())));
    }

    #[test]
    fn executable_arguments_and_environment_changes_invalidate_probe() {
        let mut cache = Vec::new();
        assert!(cached_probe(&mut cache, key(), |_| Ok(())));
        assert!(cached_probe(&mut cache, key(), |_| panic!(
            "must reuse cached success"
        )));
        let mut variants = vec![key(), key(), key(), key()];
        variants[0].program = "pwsh.exe".into();
        variants[1].args.push("-Mta".into());
        variants[2].path = Some("C:\\NewRuntime".into());
        variants[3].system_root = Some("D:\\Windows".into());
        for changed in variants {
            assert!(!cached_probe(&mut cache, changed, |_| Err(
                poem_sandbox::SandboxError::BackendNotAvailable("cannot start".into())
            )));
            assert!(cached_probe(&mut cache, key(), |_| panic!(
                "retain other interpreter probes"
            )));
        }
    }

    #[test]
    fn failed_clr_and_working_cmd_are_both_cached() {
        let mut cache = Vec::new();
        let mut cmd = key();
        cmd.program = "cmd.exe".into();
        assert!(!cached_probe(&mut cache, key(), |_| Err(
            poem_sandbox::SandboxError::BackendNotAvailable("CLR access denied".into())
        )));
        assert!(cached_probe(&mut cache, cmd.clone(), |_| Ok(())));
        for _ in 0..3 {
            assert!(!cached_probe(&mut cache, key(), |_| panic!(
                "cached CLR failure"
            )));
            assert!(cached_probe(&mut cache, cmd.clone(), |_| panic!(
                "cached CMD success"
            )));
        }
    }
}
