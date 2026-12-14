//! Files containing credentials must be private from their first byte.

use std::fs::File;
#[cfg(not(windows))]
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

/// Create a new file accessible only to its owner. Never follows an existing link.
pub fn create_new(path: &Path) -> io::Result<File> {
    #[cfg(not(windows))]
    let mut options = {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        options
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
        let filename: Vec<u16> = path.as_os_str().encode_wide().collect();
        if filename.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file path contains a NUL",
            ));
        }
        let filename: Vec<u16> = filename.into_iter().chain(Some(0)).collect();
        #[repr(C)]
        struct SecurityAttributes {
            length: u32,
            descriptor: *mut c_void,
            inherit: i32,
        }
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text: *const u16,
                revision: u32,
                descriptor: *mut *mut c_void,
                size: *mut u32,
            ) -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LocalFree(memory: *mut c_void) -> *mut c_void;
            fn CreateFileW(
                name: *const u16,
                access: u32,
                share: u32,
                attributes: *const SecurityAttributes,
                creation: u32,
                flags: u32,
                template: *mut c_void,
            ) -> *mut c_void;
        }
        // Protected DACL: only the owner receives full access, with no inherited ACEs.
        let sddl: Vec<u16> = "D:P(A;;FA;;;OW)\0".encode_utf16().collect();
        let mut descriptor = std::ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor,
            inherit: 0,
        };
        // std::OpenOptions has no security_attributes setter. Supply the DACL
        // at CREATE_NEW, so credentials are never first written with inherited access.
        let handle = unsafe {
            CreateFileW(
                filename.as_ptr(),
                0x40000000,
                7,
                &attributes,
                1,
                0x00200080,
                std::ptr::null_mut(),
            )
        };
        let result = if handle == (-1isize) as *mut c_void {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_handle(handle) })
        };
        unsafe {
            LocalFree(descriptor);
        }
        return result;
    }
    #[cfg(not(windows))]
    options.open(path)
}

/// Replace a private file atomically, without truncating or following its old path.
pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        if path.as_os_str().encode_wide().any(|unit| unit == 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file path contains a NUL",
            ));
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".private-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = create_new(&temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn MoveFileExW(source: *const u16, target: *const u16, flags: u32) -> i32;
            }
            let source: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
            let target: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0x9) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(not(windows))]
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn creation_never_overwrites_and_atomic_replacement_remains_writable() {
        let root = std::env::temp_dir().join(format!("poem-private-file-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("凭据.json");
        let mut file = create_new(&path).unwrap();
        file.write_all(b"first").unwrap();
        drop(file);
        assert_eq!(
            create_new(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        write_atomic(&path, b"replacement").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
