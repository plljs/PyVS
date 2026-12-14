//! Long-lived stdio process ownership. This is a kill-on-close Job boundary,
//! not an AppContainer filesystem/network sandbox or a per-request CPU limit.
use std::os::windows::{
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::process::{Child, Command};
use windows::{
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, HANDLE, WAIT_TIMEOUT},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread, OpenThread, ResumeThread,
                THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME, WaitForSingleObject,
            },
        },
    },
    core::{HRESULT, PCWSTR},
};

pub struct WindowsStdioJob {
    handle: OwnedHandle,
}
impl WindowsStdioJob {
    fn raw(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }
    pub fn terminate(&self) {
        unsafe {
            let _ = TerminateJobObject(self.raw(), 1);
        }
    }
}
fn own(handle: HANDLE) -> OwnedHandle {
    // Every caller passes a newly created nonborrowed Win32 handle.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// Owns creation flags: the process is suspended and windowless, then assigned
/// before its initial thread runs. Rust retains script/argument/PATH semantics.
/// Failure kills and waits for the original child handle; never resumes a
/// process discovered solely by its PID and never falls back to an unowned job.
pub fn spawn_stdio_in_job(command: &mut Command) -> Result<(Child, WindowsStdioJob), String> {
    let handle = own(unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|e| format!("Create stdio job failed: {e}"))?);
    let job = WindowsStdioJob { handle };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        )
    }
    .map_err(|e| format!("Configure stdio job failed: {e}"))?;
    let mut child = command
        .creation_flags(CREATE_SUSPENDED.0 | CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| format!("Create suspended stdio child failed: {e}"))?;
    let start = activate(&job, HANDLE(child.as_raw_handle()), child.id());
    if let Err(error) = start {
        job.terminate();
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, job))
}

fn activate(job: &WindowsStdioJob, process: HANDLE, process_id: u32) -> Result<(), String> {
    unsafe { AssignProcessToJobObject(job.raw(), process) }
        .map_err(|e| format!("Assign stdio child to job failed: {e}"))?;
    let snapshot = own(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }
        .map_err(|e| format!("Inspect suspended stdio threads failed: {e}"))?);
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    unsafe { Thread32First(HANDLE(snapshot.as_raw_handle()), &mut entry) }
        .map_err(|e| format!("Read suspended stdio thread failed: {e}"))?;
    let mut thread = None;
    loop {
        if entry.th32OwnerProcessID == process_id {
            if thread.is_some() {
                return Err("Suspended stdio child has ambiguous initial threads".into());
            }
            let handle = own(unsafe {
                OpenThread(
                    THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                    false,
                    entry.th32ThreadID,
                )
            }
            .map_err(|e| format!("Open suspended stdio thread failed: {e}"))?);
            if unsafe { GetProcessIdOfThread(HANDLE(handle.as_raw_handle())) } != process_id {
                return Err("Suspended stdio thread owner changed".into());
            }
            thread = Some(handle);
        }
        match unsafe { Thread32Next(HANDLE(snapshot.as_raw_handle()), &mut entry) } {
            Ok(()) => (),
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0) => break,
            Err(error) => return Err(format!("Inspect suspended stdio thread failed: {error}")),
        }
    }
    let thread = thread.ok_or("Suspended stdio initial thread is unavailable")?;
    // A pinned thread handle plus a still-live original process handle
    // prevents a stale snapshot/PID reuse from resuming a foreign process.

    if unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT {
        return Err("Suspended stdio child exited before activation".into());
    }
    if unsafe { ResumeThread(HANDLE(thread.as_raw_handle())) } != 1 {
        return Err("Suspended stdio initial thread could not be activated".into());
    }
    Ok(())
}

/// Spawn an asynchronous child suspended, assign its Job before any user code,
/// and retain the Job until the caller releases the process tree.
pub fn spawn_tokio_in_job(
    command: &mut tokio::process::Command,
) -> Result<(tokio::process::Child, WindowsStdioJob), String> {
    let handle = own(unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|e| format!("Create stdio job failed: {e}"))?);
    let job = WindowsStdioJob { handle };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        )
    }
    .map_err(|e| format!("Configure stdio job failed: {e}"))?;
    let mut child = command
        .creation_flags(CREATE_SUSPENDED.0 | CREATE_NO_WINDOW.0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Create suspended stdio child failed: {e}"))?;
    let activated = match (child.raw_handle(), child.id()) {
        (Some(handle), Some(id)) => activate(&job, HANDLE(handle), id),
        _ => Err("Suspended stdio child handle is unavailable".into()),
    };
    if let Err(error) = activated {
        job.terminate();
        let _ = child.start_kill();
        return Err(error);
    }
    Ok((child, job))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    use windows::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };

    #[test]
    fn suspended_job_launch_preserves_rust_command_script_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("fixture.cmd");
        std::fs::write(&script, "@echo off\r\necho job-script=%1\r\n").unwrap();
        let mut command = Command::new(script);
        command
            .arg("space value")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, _job) = spawn_stdio_in_job(&mut command).unwrap();
        assert!(child.wait().unwrap().success());
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert!(output.contains("space value"), "{output}");
    }

    #[test]
    fn stdio_job_owns_descendants_after_original_child_exits() {
        let script = "$i=New-Object Diagnostics.ProcessStartInfo; $i.FileName=Join-Path $PSHOME 'powershell.exe'; $i.Arguments='-NoLogo -NoProfile -NonInteractive -Command Start-Sleep -Seconds 30'; $i.UseShellExecute=$false; $i.CreateNoWindow=$true; $p=[Diagnostics.Process]::Start($i); [Console]::Out.WriteLine($p.Id)";
        let mut command = Command::new("powershell.exe");
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, job) = spawn_stdio_in_job(&mut command).unwrap();
        assert!(child.wait().unwrap().success());
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let descendant = own(unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE,
                false,
                line.trim().parse::<u32>().unwrap(),
            )
        }
        .unwrap());
        let handle = HANDLE(descendant.as_raw_handle());
        assert_eq!(unsafe { WaitForSingleObject(handle, 0) }, WAIT_TIMEOUT);
        drop(job);
        assert_eq!(unsafe { WaitForSingleObject(handle, 5_000) }, WAIT_OBJECT_0);
    }
}
