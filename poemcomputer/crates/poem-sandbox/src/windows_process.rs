#[cfg(windows)]
use crate::windows_pipe::OwnedWindowsHandle;
#[cfg(windows)]
use windows::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_TIMEOUT};
#[cfg(windows)]
use windows::Win32::Security::SECURITY_CAPABILITIES;
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_JOB_TIME, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, ResumeThread,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
#[cfg(windows)]
use windows::core::PCWSTR;

#[cfg(windows)]
pub(crate) struct ProcThreadAttributeList {
    _buffer: Vec<u8>,
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
}

#[cfg(windows)]
impl ProcThreadAttributeList {
    pub(crate) fn new(attribute_count: u32) -> Result<Self, String> {
        unsafe {
            let mut size = 0usize;
            let _ = InitializeProcThreadAttributeList(
                LPPROC_THREAD_ATTRIBUTE_LIST::default(),
                attribute_count,
                0,
                &mut size,
            );
            if size == 0 {
                return Err(
                    "InitializeProcThreadAttributeList did not provide an allocation size"
                        .to_string(),
                );
            }

            let mut buffer = vec![0_u8; size];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(list, attribute_count, 0, &mut size)
                .map_err(|error| format!("InitializeProcThreadAttributeList failed: {error:?}"))?;
            Ok(Self {
                _buffer: buffer,
                list,
            })
        }
    }

    pub(crate) fn raw(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.list
    }

    pub(crate) fn set_handle_allowlist(&mut self, handles: &[HANDLE]) -> Result<(), String> {
        unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(handles.as_ptr().cast()),
                std::mem::size_of_val(handles),
                None,
                None,
            )
            .map_err(|error| {
                format!("UpdateProcThreadAttribute handle allowlist failed: {error:?}")
            })
        }
    }

    pub(crate) fn set_security_capabilities(
        &mut self,
        capabilities: &SECURITY_CAPABILITIES,
    ) -> Result<(), String> {
        unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                Some(capabilities as *const _ as *const std::ffi::c_void),
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                None,
                None,
            )
            .map_err(|error| {
                format!("UpdateProcThreadAttribute AppContainer capabilities failed: {error:?}")
            })
        }
    }
}

#[cfg(windows)]
impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.list);
        }
    }
}

#[cfg(windows)]
pub(crate) struct WindowsJobObject {
    handle: OwnedWindowsHandle,
}

#[cfg(windows)]
impl WindowsJobObject {
    pub(crate) fn new(
        active_process_limit: u32,
        max_job_memory_bytes: u64,
        cpu_time_limit_ms: u64,
    ) -> Result<Self, String> {
        unsafe {
            let handle = CreateJobObjectW(None, PCWSTR::null())
                .map_err(|error| format!("CreateJobObject failed: {error:?}"))?;
            let job = Self {
                handle: OwnedWindowsHandle::new(handle),
            };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            if max_job_memory_bytes > 0 {
                limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            }
            if cpu_time_limit_ms > 0 {
                limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_TIME;
            }
            limits.BasicLimitInformation.ActiveProcessLimit = active_process_limit;
            limits.BasicLimitInformation.PerJobUserTimeLimit = cpu_time_limit_ms
                .saturating_mul(10_000)
                .min(i64::MAX as u64)
                as i64;
            limits.JobMemoryLimit = max_job_memory_bytes.min(usize::MAX as u64) as usize;
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|error| format!("SetInformationJobObject failed: {error:?}"))?;
            Ok(job)
        }
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.handle.raw()
    }

    pub(crate) fn terminate(&self, exit_code: u32) {
        unsafe {
            let _ = TerminateJobObject(self.raw(), exit_code);
        }
    }
}

#[cfg(windows)]
pub(crate) struct SuspendedWindowsProcess {
    process: OwnedWindowsHandle,
    thread: Option<OwnedWindowsHandle>,
    job: WindowsJobObject,
    assigned: bool,
}

#[cfg(windows)]
impl SuspendedWindowsProcess {
    pub(crate) fn new(process_info: PROCESS_INFORMATION, job: WindowsJobObject) -> Self {
        Self {
            process: OwnedWindowsHandle::new(process_info.hProcess),
            thread: Some(OwnedWindowsHandle::new(process_info.hThread)),
            job,
            assigned: false,
        }
    }

    pub(crate) fn assign_to_job(&mut self) -> Result<(), String> {
        unsafe {
            if let Err(error) = AssignProcessToJobObject(self.job.raw(), self.process.raw()) {
                let _ = TerminateProcess(self.process.raw(), 1);
                let _ = WaitForSingleObject(self.process.raw(), 5_000);
                return Err(format!("AssignProcessToJobObject failed: {error:?}"));
            }
        }
        self.assigned = true;
        Ok(())
    }

    pub(crate) fn resume(&mut self) -> Result<(), String> {
        let thread = self
            .thread
            .as_ref()
            .ok_or_else(|| "primary thread handle is already closed".to_string())?;
        let previous_suspend_count = unsafe { ResumeThread(thread.raw()) };
        if previous_suspend_count == u32::MAX {
            self.terminate(1);
            return Err(format!(
                "ResumeThread failed: {:?}",
                windows::core::Error::from_win32()
            ));
        }
        self.thread.take();
        Ok(())
    }

    pub(crate) fn wait(&self, timeout_ms: u32) -> Result<bool, String> {
        let result = unsafe { WaitForSingleObject(self.process.raw(), timeout_ms) };
        if result == WAIT_FAILED {
            Err(format!(
                "WaitForSingleObject failed: {:?}",
                windows::core::Error::from_win32()
            ))
        } else {
            Ok(result != WAIT_TIMEOUT)
        }
    }

    pub(crate) fn terminate(&self, exit_code: u32) {
        if self.assigned {
            self.job.terminate(exit_code);
        } else {
            unsafe {
                let _ = TerminateProcess(self.process.raw(), exit_code);
            }
        }
    }

    pub(crate) fn exit_code(&self) -> Result<u32, String> {
        let mut exit_code = 0u32;
        unsafe {
            GetExitCodeProcess(self.process.raw(), &mut exit_code)
                .map_err(|error| format!("GetExitCodeProcess failed: {error:?}"))?;
        }
        Ok(exit_code)
    }
}

#[cfg(windows)]
impl Drop for SuspendedWindowsProcess {
    fn drop(&mut self) {
        if !self.assigned {
            unsafe {
                let _ = TerminateProcess(self.process.raw(), 1);
                let _ = WaitForSingleObject(self.process.raw(), 5_000);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn attribute_list_owns_initialized_storage() {
        let attributes = ProcThreadAttributeList::new(1).unwrap();
        assert!(!attributes.raw().0.is_null());
    }

    #[test]
    fn job_object_configures_kill_on_close() {
        let job = WindowsJobObject::new(1, 64 * 1024 * 1024, 1_000).unwrap();
        assert!(!job.raw().is_invalid());
    }

    #[test]
    fn job_object_applies_process_memory_and_cpu_limits() {
        use windows::Win32::System::JobObjects::QueryInformationJobObject;

        let memory_bytes = 96 * 1024 * 1024;
        let cpu_time_ms = 2_500;
        let job = WindowsJobObject::new(3, memory_bytes, cpu_time_ms).unwrap();
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        unsafe {
            QueryInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                None,
            )
            .unwrap();
        }

        let flags = limits.BasicLimitInformation.LimitFlags;
        assert_ne!((flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE).0, 0);
        assert_ne!((flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS).0, 0);
        assert_ne!((flags & JOB_OBJECT_LIMIT_JOB_MEMORY).0, 0);
        assert_ne!((flags & JOB_OBJECT_LIMIT_JOB_TIME).0, 0);
        assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 3);
        assert_eq!(limits.JobMemoryLimit, memory_bytes as usize);
        assert_eq!(
            limits.BasicLimitInformation.PerJobUserTimeLimit,
            (cpu_time_ms * 10_000) as i64
        );
    }
}
