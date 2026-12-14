//! Per-launch metadata ACLs. No deny entry ever targets the desktop user.
use crate::{SandboxPolicy, error::SandboxError};
use std::{
    collections::HashSet,
    fs::File,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, HANDLE, HLOCAL, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0, WIN32_ERROR,
        },
        Security::{
            ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_FLAGS, ACL,
            Authorization::{
                ACCESS_MODE, DENY_ACCESS, EXPLICIT_ACCESS_W, GetSecurityInfo, NO_MULTIPLE_TRUSTEE,
                REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID,
                TRUSTEE_IS_USER, TRUSTEE_W,
            },
            CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, DeleteAce, EqualSid, GetAce,
            OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID,
        },
        Storage::FileSystem::{
            DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_READ_ATTRIBUTES,
            FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, READ_CONTROL, WRITE_DAC,
            WRITE_OWNER,
        },
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    core::{HSTRING, PWSTR},
};

// Do not deny GENERIC_WRITE itself: its READ_CONTROL/SYNCHRONIZE bits are also
// required for reads. Directory ADD_FILE/ADD_SUBDIRECTORY share the data bits.
const MUTATE: u32 = FILE_WRITE_DATA.0
    | FILE_APPEND_DATA.0
    | FILE_WRITE_EA.0
    | FILE_WRITE_ATTRIBUTES.0
    | FILE_DELETE_CHILD.0
    | DELETE.0
    | WRITE_DAC.0
    | WRITE_OWNER.0;
const ANCESTOR_MUTATE: u32 = DELETE.0 | FILE_DELETE_CHILD.0 | WRITE_DAC.0 | WRITE_OWNER.0;
const REPARSE_POINT: u32 = 0x400;
const MAX_PROTECTED_ENTRIES: usize = 32_768;

/// Shared across GUI/CLI processes so ACL read/merge/write cannot discard a
/// concurrent launch's grants or denies. Never held while a child executes.
pub(crate) struct AclUpdateLock(HANDLE);

impl AclUpdateLock {
    pub(crate) fn acquire() -> Result<Self, SandboxError> {
        let handle = unsafe {
            CreateMutexW(
                None,
                false,
                &HSTRING::from(r"Local\PoemAI.Sandbox.AclUpdate.v1"),
            )
        }
        .map_err(|e| denied(format!("cannot create ACL update mutex: {e}")))?;
        match unsafe { WaitForSingleObject(handle, 30_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            status => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                Err(denied(format!(
                    "cannot acquire ACL update mutex: {status:?}"
                )))
            }
        }
    }
}

impl Drop for AclUpdateLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

pub(crate) struct MetadataProtection {
    sid: PSID,
    // Open handles deny delete sharing, pinning every ancestor and protected
    // entry against rename/replacement until the whole job has terminated.
    entries: Vec<(PathBuf, File, bool)>,
    seen: HashSet<PathBuf>,
    reservations: Vec<(PathBuf, bool)>,
}

impl MetadataProtection {
    pub(crate) fn install(sid: PSID, policy: &SandboxPolicy) -> Result<Self, SandboxError> {
        let mut guard = Self {
            sid,
            entries: Vec::new(),
            seen: HashSet::new(),
            reservations: Vec::new(),
        };
        if policy.filesystem.level != crate::FsAccessLevel::ReadWrite {
            return Ok(guard);
        }
        for requested in policy.protected_write_paths() {
            let root = policy
                .filesystem
                .writable_roots
                .iter()
                .map(Path::new)
                .filter(|root| requested.starts_with(root))
                .max_by_key(|root| root.components().count())
                .ok_or_else(|| denied("protected path has no writable root"))?;
            let relative = requested
                .strip_prefix(root)
                .map_err(|e| denied(e.to_string()))?;
            let root = std::fs::canonicalize(root).map_err(|e| {
                denied(format!(
                    "cannot resolve metadata root '{}': {e}",
                    root.display()
                ))
            })?;
            guard.pin(&root, ANCESTOR_MUTATE, false)?;
            let mut path = root.clone();
            let components = relative.components().collect::<Vec<_>>();
            for (index, component) in components.iter().enumerate() {
                path.push(component);
                let leaf = index + 1 == components.len();
                // Git worktrees use a .git pointer file instead of a directory.
                // Protect that pointer itself; the external gitdir receives no
                // write grant merely because the workspace references it.
                if !leaf
                    && index == 0
                    && *component == std::path::Component::Normal(".git".as_ref())
                    && std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
                {
                    guard.pin(&path, MUTATE, false)?;
                    break;
                }
                // Reserve absent protected names before the process starts.
                // In particular .git/config is a file, never a directory.
                if !path.try_exists().map_err(|e| denied(e.to_string()))? {
                    let is_config = relative == Path::new(".git/config") && leaf;
                    if leaf
                        && !is_config
                        && !matches!(
                            relative.to_str(),
                            Some(".git/hooks" | ".poem" | ".poemai" | ".agents")
                        )
                    {
                        return Err(denied(format!(
                            "cannot reserve absent custom protected path '{}'; create it first",
                            path.display()
                        )));
                    }
                    let result = if is_config {
                        std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&path)
                            .map(|_| ())
                    } else {
                        std::fs::create_dir(&path)
                    };
                    if result.is_ok() {
                        guard.reservations.push((path.clone(), !is_config));
                    }
                    if let Err(e) = result
                        && e.kind() != std::io::ErrorKind::AlreadyExists
                    {
                        return Err(denied(format!(
                            "cannot reserve protected path '{}': {e}",
                            path.display()
                        )));
                    }
                }
                guard.pin(&path, if leaf { MUTATE } else { ANCESTOR_MUTATE }, leaf)?;
                if leaf {
                    guard.protect_descendants(&path)?;
                }
            }
        }
        Ok(guard)
    }

    fn pin(&mut self, path: &Path, mask: u32, inherit: bool) -> Result<(), SandboxError> {
        if self.entries.len() >= MAX_PROTECTED_ENTRIES {
            return Err(denied("metadata protection entry limit exceeded"));
        }
        if !self.seen.insert(path.to_path_buf()) {
            // A parent may itself become a protected leaf through an overlapping
            // writable root. Merge the stronger deny into the existing handle.
            let (_, handle, directory) = self.entries.iter().find(|(p, _, _)| p == path).unwrap();
            return update_handle_access(
                handle,
                self.sid,
                mask,
                inherit && *directory,
                DENY_ACCESS,
            );
        }
        let handle = std::fs::OpenOptions::new()
            .access_mode(READ_CONTROL.0 | WRITE_DAC.0 | FILE_READ_ATTRIBUTES.0)
            .share_mode(3) // READ | WRITE, deliberately excludes DELETE.
            .custom_flags(0x0220_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            .open(path)
            .map_err(|e| {
                denied(format!(
                    "cannot pin metadata path '{}': {e}",
                    path.display()
                ))
            })?;
        let metadata = handle.metadata().map_err(|e| denied(e.to_string()))?;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return Err(denied(format!(
                "protected metadata contains a reparse point: '{}'",
                path.display()
            )));
        }
        let is_directory = metadata.is_dir();
        // Record before mutation so partial initialization also revokes its SID.
        self.entries
            .push((path.to_path_buf(), handle, is_directory));
        update_handle_access(
            &self.entries.last().unwrap().1,
            self.sid,
            mask,
            inherit && is_directory,
            DENY_ACCESS,
        )
    }

    fn protect_descendants(&mut self, root: &Path) -> Result<(), SandboxError> {
        if !std::fs::symlink_metadata(root)
            .map_err(|e| denied(e.to_string()))?
            .is_dir()
        {
            return Ok(());
        }
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(&directory).map_err(|e| denied(e.to_string()))? {
                let entry = entry.map_err(|e| denied(e.to_string()))?;
                let path = entry.path();
                self.pin(&path, MUTATE, true)?;
                if entry
                    .file_type()
                    .map_err(|e| denied(e.to_string()))?
                    .is_dir()
                {
                    pending.push(path);
                }
            }
        }
        Ok(())
    }
}

impl Drop for MetadataProtection {
    fn drop(&mut self) {
        // Remove only this launch's SID, preserving host and concurrent changes.
        // Parents first ensures inherited denies are removed from children too.
        for (path, handle, directory) in &self.entries {
            if let Err(error) = update_handle_access(handle, self.sid, 0, *directory, REVOKE_ACCESS)
            {
                tracing::warn!(path = %path.display(), %error, "failed to revoke metadata protection ACL");
            }
        }
        self.entries.clear();
        // Reserve missing names only for this execution. Preserve any content
        // added by the desktop user while the sandbox was running.
        for (path, directory) in self.reservations.iter().rev() {
            let result = if *directory {
                std::fs::remove_dir(path)
            } else if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() == 0) {
                std::fs::remove_file(path)
            } else {
                continue;
            };
            if let Err(error) = result
                && error.kind() != std::io::ErrorKind::DirectoryNotEmpty
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(path = %path.display(), %error, "failed to remove empty metadata reservation");
            }
        }
    }
}

fn denied(message: impl Into<String>) -> SandboxError {
    SandboxError::FsDenied(message.into())
}

fn update_handle_access(
    file: &File,
    sid: PSID,
    mask: u32,
    inherit: bool,
    mode: ACCESS_MODE,
) -> Result<(), SandboxError> {
    let _lock = AclUpdateLock::acquire()?;
    let handle = HANDLE(file.as_raw_handle());
    unsafe {
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let result = GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        );
        if result != WIN32_ERROR(0) {
            return Err(denied(format!(
                "GetSecurityInfo(metadata) failed: {}",
                result.0
            )));
        }
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: mask,
            grfAccessMode: mode,
            grfInheritance: if inherit {
                ACE_FLAGS(CONTAINER_INHERIT_ACE.0 | OBJECT_INHERIT_ACE.0)
            } else {
                ACE_FLAGS(0)
            },
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: PWSTR(sid.0.cast()),
            },
        };
        let mut updated: *mut ACL = std::ptr::null_mut();
        if mode == REVOKE_ACCESS {
            // SetEntriesInAcl's REVOKE_ACCESS does not remove every form of
            // deny entry. Filter this launch's ordinary allow/deny ACEs from a
            // copy, preserving other principals and concurrent launches.
            if dacl.is_null() {
                let _ = LocalFree(HLOCAL(descriptor.0));
                return Ok(());
            }
            let size = (*dacl).AclSize as usize;
            let mut copy = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
            std::ptr::copy_nonoverlapping(dacl.cast::<u8>(), copy.as_mut_ptr().cast::<u8>(), size);
            let acl = copy.as_mut_ptr().cast::<ACL>();
            let result = (|| {
                for index in (0..(*acl).AceCount as u32).rev() {
                    let mut ace = std::ptr::null_mut();
                    GetAce(acl, index, &mut ace).map_err(|e| denied(e.to_string()))?;
                    let kind = *ace.cast::<u8>();
                    if kind == 0 || kind == 1 {
                        let entry_sid = if kind == 0 {
                            PSID(
                                std::ptr::addr_of_mut!(
                                    (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart
                                )
                                .cast(),
                            )
                        } else {
                            PSID(
                                std::ptr::addr_of_mut!((*ace.cast::<ACCESS_DENIED_ACE>()).SidStart)
                                    .cast(),
                            )
                        };
                        if EqualSid(entry_sid, sid).is_ok() {
                            DeleteAce(acl, index).map_err(|e| denied(e.to_string()))?;
                        }
                    }
                }
                let result = SetSecurityInfo(
                    handle,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    PSID::default(),
                    PSID::default(),
                    Some(acl.cast_const()),
                    None,
                );
                if result != WIN32_ERROR(0) {
                    return Err(denied(format!("cannot revoke metadata ACEs: {}", result.0)));
                }
                Ok(())
            })();
            let _ = LocalFree(HLOCAL(descriptor.0));
            return result;
        }
        let merge = SetEntriesInAclW(
            Some(std::slice::from_ref(&entry)),
            (!dacl.is_null()).then_some(dacl.cast_const()),
            &mut updated,
        );
        if merge != WIN32_ERROR(0) {
            let _ = LocalFree(HLOCAL(descriptor.0));
            return Err(denied(format!(
                "SetEntriesInAclW(metadata) failed: {}",
                merge.0
            )));
        }
        let result = SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            PSID::default(),
            PSID::default(),
            Some(updated.cast_const()),
            None,
        );
        let _ = LocalFree(HLOCAL(updated.cast()));
        let _ = LocalFree(HLOCAL(descriptor.0));
        if result != WIN32_ERROR(0) {
            return Err(denied(format!(
                "SetSecurityInfo(metadata) failed: {}",
                result.0
            )));
        }
    }
    Ok(())
}
