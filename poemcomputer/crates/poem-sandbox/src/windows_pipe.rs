#[cfg(windows)]
use windows::Win32::Foundation::HANDLE;

#[cfg(windows)]
pub struct OwnedWindowsHandle(HANDLE);

#[cfg(windows)]
impl OwnedWindowsHandle {
    pub(crate) fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }

    pub fn into_file(self) -> std::fs::File {
        use std::os::windows::io::FromRawHandle;
        let handle = self.0;
        std::mem::forget(self);
        unsafe { std::fs::File::from_raw_handle(handle.0) }
    }
}

#[cfg(windows)]
impl Drop for OwnedWindowsHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
pub struct WindowsPipe {
    parent: Option<OwnedWindowsHandle>,
    child: Option<OwnedWindowsHandle>,
}

#[cfg(windows)]
impl WindowsPipe {
    pub fn output() -> Result<Self, String> {
        Self::create(true)
    }

    pub fn input() -> Result<Self, String> {
        Self::create(false)
    }

    fn create(parent_reads: bool) -> Result<Self, String> {
        use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
        use windows::Win32::Security::SECURITY_ATTRIBUTES;
        use windows::Win32::System::Pipes::CreatePipe;

        unsafe {
            let mut security_attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: std::ptr::null_mut(),
                bInheritHandle: true.into(),
            };
            let mut read = HANDLE::default();
            let mut write = HANDLE::default();
            CreatePipe(&mut read, &mut write, Some(&mut security_attributes), 0)
                .map_err(|error| format!("CreatePipe failed: {error}"))?;
            let read = OwnedWindowsHandle(read);
            let write = OwnedWindowsHandle(write);
            let (parent, child) = if parent_reads {
                (read, write)
            } else {
                (write, read)
            };
            SetHandleInformation(parent.raw(), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
                .map_err(|error| format!("SetHandleInformation failed: {error}"))?;
            Ok(Self {
                parent: Some(parent),
                child: Some(child),
            })
        }
    }

    pub fn child_handle(&self) -> Result<HANDLE, String> {
        self.child
            .as_ref()
            .map(OwnedWindowsHandle::raw)
            .ok_or_else(|| "child handle has already been taken or closed".to_string())
    }

    pub fn take_parent_file(&mut self) -> Result<std::fs::File, String> {
        self.parent
            .take()
            .ok_or_else(|| "parent handle has already been taken or closed".to_string())
            .map(OwnedWindowsHandle::into_file)
    }

    pub fn take_child_file(&mut self) -> Result<std::fs::File, String> {
        self.child
            .take()
            .ok_or_else(|| "child handle has already been taken or closed".to_string())
            .map(OwnedWindowsHandle::into_file)
    }

    pub fn close_child(&mut self) {
        self.child.take();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn output_pipe_transfers_bytes_and_closes_with_raii() {
        let mut pipe = WindowsPipe::output().unwrap();
        let mut reader = pipe.take_parent_file().unwrap();
        let mut writer = pipe.take_child_file().unwrap();
        writer.write_all(b"ok").unwrap();
        drop(writer);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"ok");
    }

    #[test]
    fn input_pipe_transfers_bytes_and_closes_with_raii() {
        let mut pipe = WindowsPipe::input().unwrap();
        let mut writer = pipe.take_parent_file().unwrap();
        let mut reader = pipe.take_child_file().unwrap();
        writer.write_all(b"in").unwrap();
        drop(writer);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"in");
    }
}
