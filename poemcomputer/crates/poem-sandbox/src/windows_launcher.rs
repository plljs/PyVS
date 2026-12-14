use crate::windows_pipe::WindowsPipe;
use crate::windows_process::{ProcThreadAttributeList, SuspendedWindowsProcess, WindowsJobObject};
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::Win32::Security::SECURITY_CAPABILITIES;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};
use windows::core::{PCWSTR, PWSTR};

pub struct WindowsLaunchRequest {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    pub inherit_environment: bool,
    pub pipe_stdin: bool,
    pub active_process_limit: u32,
    pub max_job_memory_bytes: u64,
    pub cpu_time_limit_ms: u64,
    security_capabilities: Option<SECURITY_CAPABILITIES>,
    primary_token: Option<windows::Win32::Foundation::HANDLE>,
    desktop: Option<String>,
}

impl WindowsLaunchRequest {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            inherit_environment: true,
            pipe_stdin: false,
            active_process_limit: 64,
            max_job_memory_bytes: 256 * 1024 * 1024,
            cpu_time_limit_ms: 30_000,
            security_capabilities: None,
            primary_token: None,
            desktop: None,
        }
    }

    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_env(
        mut self,
        env: impl IntoIterator<Item = (impl Into<OsString>, impl Into<OsString>)>,
    ) -> Self {
        self.env = env
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        self
    }

    pub fn with_inherit_environment(mut self, inherit_environment: bool) -> Self {
        self.inherit_environment = inherit_environment;
        self
    }

    pub fn with_stdin_pipe(mut self, pipe_stdin: bool) -> Self {
        self.pipe_stdin = pipe_stdin;
        self
    }

    pub fn with_active_process_limit(mut self, active_process_limit: u32) -> Self {
        self.active_process_limit = active_process_limit.max(1);
        self
    }

    pub fn with_max_job_memory_bytes(mut self, bytes: u64) -> Self {
        self.max_job_memory_bytes = bytes.max(1);
        self
    }

    pub fn with_cpu_time_limit_ms(mut self, milliseconds: u64) -> Self {
        self.cpu_time_limit_ms = milliseconds.max(1);
        self
    }

    pub(crate) fn with_security_capabilities(
        mut self,
        security_capabilities: Option<SECURITY_CAPABILITIES>,
    ) -> Self {
        self.security_capabilities = security_capabilities;
        self
    }

    pub(crate) fn with_primary_token(mut self, token: windows::Win32::Foundation::HANDLE) -> Self {
        self.primary_token = Some(token);
        self
    }

    pub(crate) fn with_desktop(mut self, desktop: &str) -> Self {
        self.desktop = Some(desktop.into());
        self
    }
}

pub struct WindowsChild {
    process: SuspendedWindowsProcess,
    stdin: Option<std::fs::File>,
    stdout: Option<std::fs::File>,
    stderr: Option<std::fs::File>,
}

impl WindowsChild {
    pub fn take_stdin(&mut self) -> Option<std::fs::File> {
        self.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<std::fs::File> {
        self.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<std::fs::File> {
        self.stderr.take()
    }

    pub fn wait(&self, timeout_ms: u32) -> Result<bool, String> {
        self.process.wait(timeout_ms)
    }

    pub fn terminate(&self, exit_code: u32) {
        self.process.terminate(exit_code);
    }

    pub fn exit_code(&self) -> Result<u32, String> {
        self.process.exit_code()
    }
}

/// Resolve the image before granting its ACLs, using the same environment and
/// cwd rules as the actual launch. This never starts a host-side probe process.
pub(crate) fn resolve_launch_executable(request: &WindowsLaunchRequest) -> Result<PathBuf, String> {
    validate_launch_strings(request)?;
    let environment = build_launch_environment(request)?;
    resolve_windows_executable(&request.program, request, environment.as_deref())
}

pub fn launch_windows_process(request: WindowsLaunchRequest) -> Result<WindowsChild, String> {
    validate_launch_strings(&request)?;
    unsafe {
        let environment = build_launch_environment(&request)?;
        let executable =
            resolve_windows_executable(&request.program, &request, environment.as_deref())?;
        let mut executable_wide = encode_wide_nul(executable.as_os_str());
        let mut command_line = crate::windows_command_line::build_windows_command_line_wide(
            executable.as_os_str(),
            &request.args,
        );
        let cwd_wide = request
            .cwd
            .as_ref()
            .map(|cwd| encode_wide_nul(cwd.as_os_str()));
        let cwd = cwd_wide
            .as_ref()
            .map(|cwd| PCWSTR(cwd.as_ptr()))
            .unwrap_or(PCWSTR::null());

        let mut stdout_pipe = WindowsPipe::output()?;
        let mut stderr_pipe = WindowsPipe::output()?;
        let mut stdin_pipe = request.pipe_stdin.then(WindowsPipe::input).transpose()?;
        let stdout_child = stdout_pipe.child_handle()?;
        let stderr_child = stderr_pipe.child_handle()?;
        let stdin_child = stdin_pipe
            .as_ref()
            .map(WindowsPipe::child_handle)
            .transpose()?;

        let mut inherited_handles = vec![stdout_child, stderr_child];
        if let Some(stdin_child) = stdin_child {
            inherited_handles.push(stdin_child);
        }
        let attribute_count = 1 + u32::from(request.security_capabilities.is_some());
        let mut attributes = ProcThreadAttributeList::new(attribute_count)?;
        attributes.set_handle_allowlist(&inherited_handles)?;
        if let Some(capabilities) = request.security_capabilities.as_ref() {
            attributes.set_security_capabilities(capabilities)?;
        }

        let mut startup_info: STARTUPINFOEXW = std::mem::zeroed();
        let mut desktop = request
            .desktop
            .as_ref()
            .map(|name| encode_wide_nul(OsStr::new(name)));
        startup_info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        if let Some(desktop) = desktop.as_mut() {
            startup_info.StartupInfo.lpDesktop = PWSTR(desktop.as_mut_ptr());
        }
        startup_info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup_info.StartupInfo.hStdOutput = stdout_child;
        startup_info.StartupInfo.hStdError = stderr_child;
        if let Some(stdin_child) = stdin_child {
            startup_info.StartupInfo.hStdInput = stdin_child;
        }
        startup_info.lpAttributeList = attributes.raw();

        let job = WindowsJobObject::new(
            request.active_process_limit,
            request.max_job_memory_bytes,
            request.cpu_time_limit_ms,
        )?;
        let mut process_info: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = CREATE_SUSPENDED
            | CREATE_NO_WINDOW
            | CREATE_UNICODE_ENVIRONMENT
            | EXTENDED_STARTUPINFO_PRESENT;
        let created = if let Some(token) = request.primary_token {
            windows::Win32::System::Threading::CreateProcessAsUserW(
                token,
                PCWSTR(executable_wide.as_mut_ptr()),
                PWSTR(command_line.as_mut_ptr()),
                None,
                None,
                true,
                flags,
                environment
                    .as_ref()
                    .map(|environment| environment.as_ptr().cast()),
                cwd,
                &startup_info.StartupInfo,
                &mut process_info,
            )
        } else {
            CreateProcessW(
                PCWSTR(executable_wide.as_mut_ptr()),
                PWSTR(command_line.as_mut_ptr()),
                None,
                None,
                true,
                CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                environment
                    .as_ref()
                    .map(|environment| environment.as_ptr().cast()),
                cwd,
                &startup_info.StartupInfo,
                &mut process_info,
            )
        };
        created.map_err(|error| format!("Windows process creation failed: {error:?}"))?;

        // Own the suspended child before any fallible verification so failures
        // terminate it and close both process handles without running user code.
        let mut process = SuspendedWindowsProcess::new(process_info, job);
        if let Some(capabilities) = request.security_capabilities.as_ref() {
            verify_appcontainer_token(process_info.hProcess, capabilities, request.primary_token)?;
        }
        stdout_pipe.close_child();
        stderr_pipe.close_child();
        if let Some(stdin_pipe) = stdin_pipe.as_mut() {
            stdin_pipe.close_child();
        }
        process.assign_to_job()?;
        process.resume()?;

        let stdin_parent = stdin_pipe
            .map(|mut pipe| pipe.take_parent_file())
            .transpose()?;
        let stdout_parent = stdout_pipe.take_parent_file()?;
        let stderr_parent = stderr_pipe.take_parent_file()?;

        Ok(WindowsChild {
            process,
            stdin: stdin_parent,
            stdout: Some(stdout_parent),
            stderr: Some(stderr_parent),
        })
    }
}

fn verify_appcontainer_token(
    process: windows::Win32::Foundation::HANDLE,
    expected: &SECURITY_CAPABILITIES,
    primary: Option<windows::Win32::Foundation::HANDLE>,
) -> Result<(), String> {
    use crate::windows_restricted_token::{TokenHandle, token_information};
    use windows::Win32::Security::{
        EqualSid, IsTokenRestricted, TOKEN_APPCONTAINER_INFORMATION, TOKEN_GROUPS, TOKEN_QUERY,
        TokenAppContainerSid, TokenIsAppContainer, TokenRestrictedSids,
    };
    unsafe {
        let mut raw = windows::Win32::Foundation::HANDLE::default();
        windows::Win32::System::Threading::OpenProcessToken(process, TOKEN_QUERY, &mut raw)
            .map_err(|e| format!("cannot inspect sandbox child token: {e}"))?;
        let token = TokenHandle(raw);
        let appcontainer =
            token_information(token.0, TokenIsAppContainer).map_err(|e| e.to_string())?;
        if *appcontainer.as_ptr().cast::<u32>() != 1 {
            return Err("sandbox child is not an AppContainer".into());
        }
        let identity =
            token_information(token.0, TokenAppContainerSid).map_err(|e| e.to_string())?;
        let identity = &*identity.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>();
        if EqualSid(identity.TokenAppContainer, expected.AppContainerSid).is_err() {
            return Err(
                "sandbox child AppContainer identity differs from requested identity".into(),
            );
        }
        if let Some(primary) = primary {
            if IsTokenRestricted(token.0).is_err() {
                return Err("sandbox child lost its restricting token".into());
            }
            let expected =
                token_information(primary, TokenRestrictedSids).map_err(|e| e.to_string())?;
            let actual =
                token_information(token.0, TokenRestrictedSids).map_err(|e| e.to_string())?;
            let expected = &*expected.as_ptr().cast::<TOKEN_GROUPS>();
            let actual = &*actual.as_ptr().cast::<TOKEN_GROUPS>();
            let actual =
                std::slice::from_raw_parts(actual.Groups.as_ptr(), actual.GroupCount as usize);
            for group in
                std::slice::from_raw_parts(expected.Groups.as_ptr(), expected.GroupCount as usize)
            {
                if !actual
                    .iter()
                    .any(|candidate| EqualSid(group.Sid, candidate.Sid).is_ok())
                {
                    return Err("sandbox child lost a restricting SID".into());
                }
            }
        }
        Ok(())
    }
}

fn validate_launch_strings(request: &WindowsLaunchRequest) -> Result<(), String> {
    let nul = |value: &OsStr| value.encode_wide().any(|unit| unit == 0);
    if request.program.as_os_str().is_empty() || nul(request.program.as_os_str()) {
        return Err("Windows launch program must be nonempty and cannot contain NUL".into());
    }
    if request.args.iter().any(|argument| nul(argument)) {
        return Err("Windows launch arguments cannot contain NUL".into());
    }
    if request
        .cwd
        .as_ref()
        .is_some_and(|directory| nul(directory.as_os_str()))
    {
        return Err("Windows launch working directory cannot contain NUL".into());
    }
    Ok(())
}

fn encode_wide_nul(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn build_launch_environment(request: &WindowsLaunchRequest) -> Result<Option<Vec<u16>>, String> {
    if request.env.is_empty() && request.inherit_environment {
        return Ok(None);
    }
    let mut entries = if request.inherit_environment {
        crate::windows_environment::inherited_windows_environment()?
    } else {
        Vec::new()
    };
    for (key, value) in &request.env {
        entries.retain(|(existing, _)| !windows_environment_key_eq(existing, key));
        entries.push((key.clone(), value.clone()));
    }
    if !request.inherit_environment {
        // 不继承时，补充 Windows shell 所需的最小集合。
        // 这是回退路径；主路径（inherit_environment=true）从父进程获取所有变量。
        crate::windows_environment::ensure_windows_shell_environment(&mut entries);
    }
    crate::windows_environment::build_windows_environment_block(entries).map(Some)
}

fn windows_environment_key_eq(left: &OsStr, right: &OsStr) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

fn conventional_executable_path(path: PathBuf) -> PathBuf {
    // Windows PowerShell/.NET Framework cannot start reliably when its module
    // path uses the verbatim prefix returned by canonicalize. Preserve UTF-16
    // while restoring ordinary DOS/UNC spelling; leave device paths alone.
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.len() >= 7
        && units.len() - 4 < 260
        && units[..4] == [92, 92, 63, 92]
        && units[5] == 58
        && units[6] == 92
    {
        return OsString::from_wide(&units[4..]).into();
    }
    if units.starts_with(&[92, 92, 63, 92, 85, 78, 67, 92]) && units.len() - 6 < 260 {
        let mut ordinary = vec![92, 92];
        ordinary.extend_from_slice(&units[8..]);
        return OsString::from_wide(&ordinary).into();
    }
    path
}

fn resolve_windows_executable(
    program: &Path,
    request: &WindowsLaunchRequest,
    environment: Option<&[u16]>,
) -> Result<PathBuf, String> {
    let cwd = request.cwd.as_deref().unwrap_or_else(|| Path::new("."));
    if program.is_absolute() || program.components().count() > 1 {
        let candidate = if program.is_absolute() {
            program.to_path_buf()
        } else {
            cwd.join(program)
        };
        return std::fs::canonicalize(candidate)
            .and_then(|path| {
                if path.is_file() {
                    Ok(conventional_executable_path(path))
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "Executable is not a file",
                    ))
                }
            })
            .map_err(|error| format!("Windows executable path is unavailable: {error}"));
    }
    let mut names = vec![program.as_os_str().to_os_string()];
    if program.extension().is_none() {
        let mut executable = program.as_os_str().to_os_string();
        executable.push(".exe");
        names.push(executable);
    }
    // Resolve against the exact environment block that CreateProcess receives,
    // including case-insensitive overrides and minimal-environment fallbacks.
    let search_path = match environment {
        None => std::env::var_os("PATH"),
        Some(block) => block.split(|unit| *unit == 0).find_map(|entry| {
            let separator = entry.iter().position(|unit| *unit == b'=' as u16)?;
            let key = OsString::from_wide(&entry[..separator]);
            windows_environment_key_eq(&key, OsStr::new("PATH"))
                .then(|| OsString::from_wide(&entry[separator + 1..]))
        }),
    };
    let directories = search_path
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    for directory in directories {
        let directory = if directory.is_absolute() {
            directory
        } else {
            cwd.join(directory)
        };
        for name in &names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return std::fs::canonicalize(candidate)
                    .map(conventional_executable_path)
                    .map_err(|error| error.to_string());
            }
        }
    }
    Err(format!(
        "Windows executable was not found: {}",
        program.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn invalid_launch_strings_are_rejected_before_process_creation() {
        for request in [
            WindowsLaunchRequest::new(""),
            WindowsLaunchRequest::new("cmd.exe\0ignored"),
            WindowsLaunchRequest::new("cmd.exe").with_args(["/C", "echo visible\0ignored"]),
        ] {
            assert!(
                launch_windows_process(request)
                    .err()
                    .unwrap()
                    .contains("NUL")
            );
        }
        let mut request = WindowsLaunchRequest::new("cmd.exe");
        request.cwd = Some(PathBuf::from("C:\\valid\0ignored"));
        assert!(
            launch_windows_process(request)
                .err()
                .unwrap()
                .contains("working directory")
        );
    }

    #[test]
    fn dropping_launcher_child_terminates_its_live_descendant_job() {
        use std::io::BufRead;
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        let script = "$i=New-Object Diagnostics.ProcessStartInfo; $i.FileName=Join-Path $PSHOME 'powershell.exe'; $i.Arguments='-NoLogo -NoProfile -NonInteractive -Command Start-Sleep -Seconds 30'; $i.UseShellExecute=$false; $i.CreateNoWindow=$true; $p=[Diagnostics.Process]::Start($i); [Console]::Out.WriteLine($p.Id)";
        let mut child =
            launch_windows_process(WindowsLaunchRequest::new("powershell.exe").with_args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ]))
            .unwrap();
        assert!(child.wait(10_000).unwrap());
        assert_eq!(child.exit_code().unwrap(), 0);
        let mut line = String::new();
        std::io::BufReader::new(child.take_stdout().unwrap())
            .read_line(&mut line)
            .unwrap();
        let pid = line.trim().parse::<u32>().unwrap();
        // Hold the actual process handle before closing the job; no PID-based
        // kill or post-exit PID lookup can affect an unrelated replacement.
        let descendant = crate::windows_pipe::OwnedWindowsHandle::new(
            unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap(),
        );
        assert_eq!(
            unsafe { WaitForSingleObject(descendant.raw(), 0) },
            WAIT_TIMEOUT
        );
        drop(child);
        assert_eq!(
            unsafe { WaitForSingleObject(descendant.raw(), 5_000) },
            WAIT_OBJECT_0
        );
    }

    #[test]
    fn executable_lookup_uses_child_path_overrides_and_working_directory() {
        let temp = tempfile::tempdir().unwrap();
        for directory in ["first", "second"] {
            std::fs::create_dir(temp.path().join(directory)).unwrap();
            std::fs::write(
                temp.path().join(directory).join("fixture.exe"),
                b"lookup-only",
            )
            .unwrap();
        }
        let mut request = WindowsLaunchRequest::new("fixture");
        request.cwd = Some(temp.path().to_path_buf());
        request.env = vec![
            ("PATH".into(), "first".into()),
            ("path".into(), "second".into()),
        ];
        for inherit in [false, true] {
            request.inherit_environment = inherit;
            let block = build_launch_environment(&request).unwrap();
            assert_eq!(
                resolve_windows_executable(&request.program, &request, block.as_deref()).unwrap(),
                conventional_executable_path(
                    temp.path()
                        .join("second/fixture.exe")
                        .canonicalize()
                        .unwrap()
                )
            );
        }
        request.program = "first/fixture.exe".into();
        let block = build_launch_environment(&request).unwrap();
        assert_eq!(
            resolve_windows_executable(&request.program, &request, block.as_deref()).unwrap(),
            conventional_executable_path(
                temp.path()
                    .join("first/fixture.exe")
                    .canonicalize()
                    .unwrap()
            )
        );
        request.program = "missing/fixture.exe".into();
        assert!(resolve_windows_executable(&request.program, &request, block.as_deref()).is_err());
    }

    #[test]
    fn launches_real_executable_from_explicit_child_path() {
        let temp = tempfile::tempdir().unwrap();
        let system = std::env::var_os("SystemRoot").unwrap();
        std::fs::copy(
            PathBuf::from(system).join("System32/cmd.exe"),
            temp.path().join("poem-launch-path-fixture.exe"),
        )
        .unwrap();
        let mut child = launch_windows_process(
            WindowsLaunchRequest::new("poem-launch-path-fixture")
                .with_env([("PATH", temp.path().as_os_str())])
                .with_args(["/D", "/C", "echo child-path-selected"]),
        )
        .unwrap();
        assert!(child.wait(10_000).unwrap());
        assert_eq!(child.exit_code().unwrap(), 0);
        let mut output = String::new();
        child
            .take_stdout()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert!(output.contains("child-path-selected"));
    }

    #[test]
    fn cmd_preserves_quotes_in_scripts_and_executable_paths() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("input file.txt"), "quoted-script-ok").unwrap();
        let mut child = launch_windows_process(
            WindowsLaunchRequest::new("cmd.exe")
                .with_args([
                    "/D",
                    "/C",
                    r#"type "input file.txt" >"output file.txt" & type "output file.txt""#,
                ])
                .with_cwd(temp.path()),
        )
        .unwrap();
        assert!(child.wait(5_000).unwrap());
        let mut output = String::new();
        child
            .take_stdout()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(child.exit_code().unwrap(), 0, "{output}");
        assert_eq!(output, "quoted-script-ok");
        assert_eq!(
            std::fs::read_to_string(temp.path().join("output file.txt")).unwrap(),
            "quoted-script-ok"
        );

        let program = temp.path().join("nested cmd.exe");
        std::fs::copy(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/cmd.exe"),
            &program,
        )
        .unwrap();
        let script = format!(r#""{}" /D /C echo quoted-program-ok"#, program.display());
        let mut child = launch_windows_process(
            WindowsLaunchRequest::new("cmd.exe").with_args(["/D", "/C", &script]),
        )
        .unwrap();
        assert!(child.wait(5_000).unwrap());
        let mut output = String::new();
        child
            .take_stdout()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(child.exit_code().unwrap(), 0, "{output}");
        assert_eq!(output.trim(), "quoted-program-ok");
    }

    #[test]
    fn launcher_transfers_stdin_and_captures_output() {
        let mut child = launch_windows_process(
            WindowsLaunchRequest::new("powershell.exe")
                .with_args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "[Console]::Out.Write([Console]::In.ReadToEnd())",
                ])
                .with_stdin_pipe(true),
        )
        .unwrap();
        let mut stdin = child.take_stdin().unwrap();
        stdin.write_all(b"launcher-stdin").unwrap();
        drop(stdin);
        assert!(child.wait(10_000).unwrap());
        assert_eq!(child.exit_code().unwrap(), 0);
        let mut stdout = Vec::new();
        child
            .take_stdout()
            .unwrap()
            .read_to_end(&mut stdout)
            .unwrap();
        assert_eq!(stdout, b"launcher-stdin");
    }

    #[test]
    fn environment_override_is_case_insensitive() {
        let request = WindowsLaunchRequest::new("cmd.exe")
            .with_env([("path", "override")])
            .with_inherit_environment(true);
        let environment = build_launch_environment(&request).unwrap().unwrap();
        let path_entries = environment
            .split(|unit| *unit == 0)
            .filter(|entry| {
                String::from_utf16_lossy(entry)
                    .to_ascii_lowercase()
                    .starts_with("path=")
            })
            .count();
        assert_eq!(path_entries, 1);
    }

    #[test]
    fn explicit_environment_can_start_powershell_without_environment_error() {
        // 沙箱使用显式的、过滤的环境执行命令。将其保留为集成风格的回归测试：
        // 格式错误的块被构建器接受，但被 CreateProcessW 以 ERROR_ENVVAR_NOT_FOUND (203) 拒绝。
        let mut child = launch_windows_process(
            WindowsLaunchRequest::new("powershell.exe")
                .with_args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "[Console]::Out.Write($env:SystemRoot)",
                ])
                .with_env([("PATH", std::env::var("PATH").unwrap_or_default())])
                .with_inherit_environment(false),
        )
        .unwrap();
        assert!(child.wait(10_000).unwrap());
        assert_eq!(child.exit_code().unwrap(), 0);
        let mut stdout = Vec::new();
        child
            .take_stdout()
            .unwrap()
            .read_to_end(&mut stdout)
            .unwrap();
        assert!(!stdout.is_empty());
    }
}
