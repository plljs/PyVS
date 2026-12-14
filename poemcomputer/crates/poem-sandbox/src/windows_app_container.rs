use crate::FsAccessLevel;
use crate::error::SandboxError;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use windows::Win32::Foundation::{HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ACCESS_MODE, ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows::Win32::Security::Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile};
use windows::Win32::Security::{
    ACE_FLAGS, ACL, CONTAINER_INHERIT_ACE, CopySid, DACL_SECURITY_INFORMATION, FreeSid,
    GetLengthSid, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES,
};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};
use windows::Win32::System::Com::CoCreateGuid;
use windows::core::{HSTRING, PCWSTR, PWSTR};

pub(crate) struct AppContainerProfile {
    sid: PSID,
    name: String,
    restricting_sid_bytes: Vec<u32>,
    restricted_token: crate::windows_restricted_token::RestrictedToken,
    desktop: Option<PrivateDesktop>,
    granted_access: std::cell::RefCell<AppliedPathGrants>,
    configuration_handles: std::cell::RefCell<Vec<std::fs::File>>,
    metadata_protection:
        std::cell::RefCell<Option<crate::windows_metadata_protection::MetadataProtection>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrantPrincipal {
    AppContainer,
    Restricting,
}

#[derive(Debug)]
struct AppliedPathGrant {
    path: std::path::PathBuf,
    principal: GrantPrincipal,
    is_directory: bool,
}

#[derive(Default)]
struct AppliedPathGrants {
    entries: Vec<AppliedPathGrant>,
}

impl AppliedPathGrants {
    fn apply(
        &mut self,
        path: &Path,
        principal: GrantPrincipal,
        is_directory: bool,
        grant: impl FnOnce() -> Result<(), SandboxError>,
    ) -> Result<(), SandboxError> {
        grant()?;
        // A failed best-effort grant must not authorize later launches or
        // schedule a DACL rewrite at cleanup. Track each SID independently so
        // a partially successful workspace grant can still be rolled back.
        self.entries.push(AppliedPathGrant {
            path: path.to_path_buf(),
            principal,
            is_directory,
        });
        Ok(())
    }

    fn covers_executable(&self, executable: &Path) -> bool {
        self.entries.iter().any(|grant| {
            grant.principal == GrantPrincipal::AppContainer
                && (executable == grant.path
                    || grant.is_directory && executable.starts_with(&grant.path))
        })
    }
}

/// A launch owns its desktop; never grant a sandbox principal access to the
/// user's interactive desktop or switch the GUI process's window station.
struct PrivateDesktop {
    handle: windows::Win32::System::StationsAndDesktops::HDESK,
    name: String,
}

impl PrivateDesktop {
    fn new(name: &str, token: windows::Win32::Foundation::HANDLE) -> Result<Self, SandboxError> {
        use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
        use windows::Win32::Security::{
            GetSecurityDescriptorSacl, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES,
            SECURITY_DESCRIPTOR, SetSecurityDescriptorDacl, SetSecurityDescriptorSacl,
            TOKEN_DEFAULT_DACL, TokenDefaultDacl,
        };
        use windows::Win32::System::StationsAndDesktops::{
            CreateDesktopW, DESKTOP_CONTROL_FLAGS, GetProcessWindowStation,
            GetUserObjectInformationW, UOI_NAME,
        };
        unsafe {
            let acl = crate::windows_restricted_token::token_information(token, TokenDefaultDacl)?;
            let acl = &*acl.as_ptr().cast::<TOKEN_DEFAULT_DACL>();
            // AppContainer children run at Low IL. An unlabelled desktop is
            // Medium IL and USER32 initialization fails even when its DACL
            // authorizes the package. Label only this launch's private desktop.
            let mut label_descriptor = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from("S:(ML;;NW;;;LW)"),
                1,
                &mut label_descriptor,
                None,
            )
            .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
            let result = (|| {
                let mut descriptor = SECURITY_DESCRIPTOR::default();
                let descriptor_ptr =
                    PSECURITY_DESCRIPTOR((&mut descriptor as *mut SECURITY_DESCRIPTOR).cast());
                InitializeSecurityDescriptor(descriptor_ptr, 1)
                    .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
                SetSecurityDescriptorDacl(descriptor_ptr, true, Some(acl.DefaultDacl), false)
                    .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
                let mut present = Default::default();
                let mut defaulted = Default::default();
                let mut sacl = std::ptr::null_mut();
                GetSecurityDescriptorSacl(
                    label_descriptor,
                    &mut present,
                    &mut sacl,
                    &mut defaulted,
                )
                .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
                SetSecurityDescriptorSacl(descriptor_ptr, true, Some(sacl), false)
                    .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
                let attributes = SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor_ptr.0,
                    bInheritHandle: false.into(),
                };
                let station = GetProcessWindowStation()
                    .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
                let station_handle = windows::Win32::Foundation::HANDLE(station.0);
                let mut station_name_bytes = 0;
                let _ = GetUserObjectInformationW(
                    station_handle,
                    UOI_NAME,
                    None,
                    0,
                    Some(&mut station_name_bytes),
                );
                let mut station_name = vec![0u16; (station_name_bytes as usize).div_ceil(2)];
                GetUserObjectInformationW(
                    station_handle,
                    UOI_NAME,
                    Some(station_name.as_mut_ptr().cast()),
                    station_name_bytes,
                    None,
                )
                .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
                let station_name = String::from_utf16_lossy(
                    &station_name[..station_name
                        .iter()
                        .position(|ch| *ch == 0)
                        .unwrap_or(station_name.len())],
                );
                let handle = CreateDesktopW(
                    &HSTRING::from(name),
                    PCWSTR::null(),
                    None,
                    DESKTOP_CONTROL_FLAGS(0),
                    windows::Win32::Foundation::GENERIC_ALL.0,
                    Some(&attributes),
                )
                .map_err(|e| {
                    SandboxError::BackendNotAvailable(format!(
                        "cannot create private sandbox desktop: {e}"
                    ))
                })?;
                Ok(Self {
                    handle,
                    // CreateProcessAsUser must select the same station where
                    // this desktop was created, including under service tokens.
                    name: format!("{station_name}\\{name}"),
                })
            })();
            let _ = LocalFree(HLOCAL(label_descriptor.0));
            result
        }
    }
}

impl Drop for PrivateDesktop {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::StationsAndDesktops::CloseDesktop(self.handle);
        }
    }
}

impl AppContainerProfile {
    pub(crate) fn for_workspace(workspace: &Path) -> Result<Self, SandboxError> {
        let canonical_workspace = std::fs::canonicalize(workspace).map_err(|error| {
            SandboxError::FsDenied(format!(
                "AppContainer workspace cannot be canonicalized: {error}"
            ))
        })?;
        let mut hasher = DefaultHasher::new();
        canonical_workspace.hash(&mut hasher);
        // A fresh SID per launch prevents read/write grants from accumulating
        // across concurrent sessions or later, more restrictive policies.
        let nonce = unsafe { CoCreateGuid() }.map_err(|error| {
            SandboxError::BackendNotAvailable(format!(
                "AppContainer identity generation failed: {error}"
            ))
        })?;
        let name = format!(
            "PoemAI.Sandbox.{:016x}.{:08x}{:04x}{:04x}{:016x}",
            hasher.finish(),
            nonce.data1,
            nonce.data2,
            nonce.data3,
            u64::from_be_bytes(nonce.data4)
        );
        let windows_name = HSTRING::from(&name);
        let sid = unsafe {
            CreateAppContainerProfile(
                &windows_name,
                &windows_name,
                &HSTRING::from("PoemAI workspace sandbox"),
                None,
            )
        }
        .map_err(|error| {
            SandboxError::BackendNotAvailable(format!("CreateAppContainerProfile failed: {error}"))
        })?;
        if sid.is_invalid() {
            unsafe {
                let _ = DeleteAppContainerProfile(&windows_name);
            }
            return Err(SandboxError::BackendNotAvailable(
                "AppContainer returned an invalid SID".to_string(),
            ));
        }
        let restricting_sid_bytes = match unique_restricting_sid() {
            Ok(bytes) => bytes,
            Err(error) => {
                unsafe {
                    let _ = DeleteAppContainerProfile(&windows_name);
                    let _ = FreeSid(sid);
                }
                return Err(error);
            }
        };
        let restricting_sid = PSID(restricting_sid_bytes.as_ptr().cast_mut().cast());
        let restricted_token =
            match crate::windows_restricted_token::RestrictedToken::create_with_sid(Some(
                restricting_sid,
            )) {
                Ok(token) => token,
                Err(error) => {
                    unsafe {
                        let _ = DeleteAppContainerProfile(&windows_name);
                        let _ = FreeSid(sid);
                    }
                    return Err(error);
                }
            };
        if let Err(error) = restricted_token.grant_default_object_access(sid) {
            unsafe {
                let _ = DeleteAppContainerProfile(&windows_name);
                let _ = FreeSid(sid);
            }
            return Err(error);
        }
        let mut profile = Self {
            sid,
            name,
            restricting_sid_bytes,
            restricted_token,
            desktop: None,
            granted_access: std::cell::RefCell::new(AppliedPathGrants::default()),
            configuration_handles: std::cell::RefCell::new(Vec::new()),
            metadata_protection: std::cell::RefCell::new(None),
        };
        profile.desktop = Some(PrivateDesktop::new(
            &profile.name,
            profile.restricted_token.handle(),
        )?);
        Ok(profile)
    }

    fn restricting_sid(&self) -> PSID {
        PSID(self.restricting_sid_bytes.as_ptr().cast_mut().cast())
    }

    pub(crate) fn security_capabilities(&self) -> SECURITY_CAPABILITIES {
        SECURITY_CAPABILITIES {
            AppContainerSid: self.sid,
            Capabilities: std::ptr::null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn restricted_token(&self) -> windows::Win32::Foundation::HANDLE {
        self.restricted_token.handle()
    }

    pub(crate) fn desktop_name(&self) -> &str {
        &self
            .desktop
            .as_ref()
            .expect("profile desktop is initialized")
            .name
    }

    pub(crate) fn grant_workspace_access(
        &self,
        workspace: &Path,
        level: FsAccessLevel,
    ) -> Result<(), SandboxError> {
        let access_mask = match level {
            FsAccessLevel::ReadOnly => FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
            FsAccessLevel::ReadWrite => {
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | FILE_GENERIC_EXECUTE.0 | DELETE.0
            }
            _ => {
                return Err(SandboxError::InvalidConfig(
                    "AppContainer workspace ACL requires ReadOnly or ReadWrite policy".to_string(),
                ));
            }
        };
        // Inheritable root ACEs cover descendants without walking long paths or
        // following reparse points. Record each successful SID grant separately.
        let is_directory = workspace.is_dir();
        self.grant_path_access(
            workspace,
            GrantPrincipal::AppContainer,
            access_mask,
            is_directory,
        )?;
        self.grant_path_access(
            workspace,
            GrantPrincipal::Restricting,
            access_mask,
            is_directory,
        )?;
        Ok(())
    }

    fn grant_path_access(
        &self,
        path: &Path,
        principal: GrantPrincipal,
        access_mask: u32,
        is_directory: bool,
    ) -> Result<(), SandboxError> {
        let sid = match principal {
            GrantPrincipal::AppContainer => self.sid,
            GrantPrincipal::Restricting => self.restricting_sid(),
        };
        self.granted_access
            .borrow_mut()
            .apply(path, principal, is_directory, || {
                grant_path_access(path, sid, access_mask, is_directory)
            })
    }

    pub(crate) fn protect_runtime_configuration(
        &self,
        workspace: &Path,
    ) -> Result<(), SandboxError> {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        // Keep create/write/pin atomic with respect to other launches. A reader
        // that denies write sharing cannot pin a file while another launch is
        // still writing its initial contents. Release before children run.
        let _lock = crate::windows_metadata_protection::AclUpdateLock::acquire()?;
        for directory in [".poem", ".poemai"] {
            let path = workspace.join(directory);
            std::fs::create_dir_all(&path)
                .map_err(|error| SandboxError::FsDenied(error.to_string()))?;
            let actual = std::fs::canonicalize(&path)
                .map_err(|error| SandboxError::FsDenied(error.to_string()))?;
            let root = std::fs::canonicalize(workspace)
                .map_err(|error| SandboxError::FsDenied(error.to_string()))?;
            if !actual.starts_with(&root) {
                return Err(SandboxError::FsDenied(
                    "configuration directory points outside workspace".into(),
                ));
            }
            let directory_handle = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x02200000)
                .open(&actual)
                .map_err(|error| {
                    SandboxError::FsDenied(format!("cannot pin configuration directory: {error}"))
                })?;
            self.configuration_handles
                .borrow_mut()
                .push(directory_handle);
            for name in [
                "settings.json",
                "settings.local.json",
                "cowork_settings.json",
                "security.config.toml",
            ] {
                let file = actual.join(name);
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&file)
                {
                    Ok(mut created) => {
                        created
                            .write_all(if name.ends_with(".json") { b"{}" } else { b"" })
                            .map_err(|error| SandboxError::FsDenied(error.to_string()))?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(SandboxError::FsDenied(error.to_string())),
                }
                if std::fs::symlink_metadata(&file)
                    .map_err(|error| SandboxError::FsDenied(error.to_string()))?
                    .file_type()
                    .is_symlink()
                {
                    return Err(SandboxError::FsDenied(
                        "configuration file is a reparse point".into(),
                    ));
                }
                let handle = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(1)
                    .custom_flags(0x00200000)
                    .open(&file)
                    .map_err(|error| {
                        SandboxError::FsDenied(format!(
                            "cannot protect configuration file: {error}"
                        ))
                    })?;
                self.configuration_handles.borrow_mut().push(handle);
            }
        }
        Ok(())
    }

    pub(crate) fn protect_metadata(
        &self,
        policy: &crate::SandboxPolicy,
    ) -> Result<(), SandboxError> {
        *self.metadata_protection.borrow_mut() = Some(
            crate::windows_metadata_protection::MetadataProtection::install(
                self.restricting_sid(),
                policy,
            )?,
        );
        Ok(())
    }

    pub(crate) fn authorize_executable(&self, executable: &Path) -> Result<(), SandboxError> {
        let executable = std::fs::canonicalize(executable)
            .map_err(|e| SandboxError::ExecutionFailed(e.to_string()))?;
        if std::env::var_os("SystemRoot")
            .and_then(|root| std::fs::canonicalize(root).ok())
            .is_some_and(|root| executable.starts_with(root))
        {
            // Windows supplies the package read/execute ACLs for system images;
            // a normal desktop user must never try to rewrite system ACLs.
            return Ok(());
        }
        if self.granted_access.borrow().covers_executable(&executable) {
            return Ok(());
        }
        // Only known installation roots may contribute runtime directories.
        // An arbitrary external executable must not implicitly authorize its
        // whole parent (possibly a home directory or a volume root).
        let installed = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .iter()
            .filter_map(std::env::var_os)
            .map(std::path::PathBuf::from)
            .chain(
                std::env::var_os("LOCALAPPDATA")
                    .map(|root| std::path::PathBuf::from(root).join("Programs")),
            )
            .filter_map(|root| std::fs::canonicalize(root).ok())
            .any(|root| executable.starts_with(root));
        let path = if installed {
            let directory = executable.parent().ok_or_else(|| {
                SandboxError::ExecutionFailed("executable has no parent directory".into())
            })?;
            if directory
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
            {
                directory.parent().unwrap_or(directory)
            } else {
                directory
            }
        } else {
            &executable
        };
        // Existing machine-wide RX can suffice even when the desktop user
        // cannot modify an installation's DACL. Launch remains AppContainer-only.
        if let Err(error) = self.grant_path_access(
            path,
            GrantPrincipal::AppContainer,
            FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
            path.is_dir(),
        ) {
            tracing::debug!(path = %path.display(), %error, "using existing executable ACLs");
        }
        Ok(())
    }
}

// A fresh ordinary SID is added to the restricting set. Package identity alone
// does not make metadata deny ACEs effective for the restricted access check.
fn unique_restricting_sid() -> Result<Vec<u32>, SandboxError> {
    unsafe {
        let nonce = CoCreateGuid().map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
        let text = format!(
            "S-1-5-21-{}-{}-{}-{}",
            nonce.data1,
            u32::from(nonce.data2) << 16 | u32::from(nonce.data3),
            u32::from_be_bytes(nonce.data4[..4].try_into().unwrap()),
            u32::from_be_bytes(nonce.data4[4..].try_into().unwrap())
        );
        let mut sid = PSID::default();
        ConvertStringSidToSidW(&HSTRING::from(text), &mut sid)
            .map_err(|e| SandboxError::BackendNotAvailable(e.to_string()))?;
        let copied = (|| {
            let length = GetLengthSid(sid);
            let mut bytes = vec![0u32; (length as usize).div_ceil(4)];
            CopySid(length, PSID(bytes.as_mut_ptr().cast()), sid).map_err(|e| {
                SandboxError::BackendNotAvailable(format!(
                    "cannot copy sandbox restricting SID: {e}"
                ))
            })?;
            Ok(bytes)
        })();
        let _ = LocalFree(HLOCAL(sid.0));
        copied
    }
}

fn grant_path_access(
    path: &Path,
    sid: PSID,
    access_mask: u32,
    is_directory: bool,
) -> Result<(), SandboxError> {
    update_path_access(path, sid, access_mask, is_directory, GRANT_ACCESS)
}

fn update_path_access(
    path: &Path,
    sid: PSID,
    access_mask: u32,
    is_directory: bool,
    mode: ACCESS_MODE,
) -> Result<(), SandboxError> {
    let _lock = crate::windows_metadata_protection::AclUpdateLock::acquire()?;
    let path_text = path.to_string_lossy().to_string();
    // Security APIs otherwise interpret paths through the legacy MAX_PATH
    // parser. Prefix absolute paths with the Win32 extended-length marker so
    // long project trees (for example deeply nested node_modules) remain
    // authorizable. Keep the unprefixed text for diagnostics.
    unsafe {
        let mut existing_dacl: *mut ACL = std::ptr::null_mut();
        let mut security_descriptor = PSECURITY_DESCRIPTOR::default();
        let plain_wide = HSTRING::from(&path_text);
        let mut get_result = GetNamedSecurityInfoW(
            PCWSTR(plain_wide.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut existing_dacl),
            None,
            &mut security_descriptor,
        );
        // Retry with the extended-length form only when the regular Win32
        // parser rejects a long/UNC path.
        let security_path_text;
        let path_wide;
        if get_result == WIN32_ERROR(123) {
            security_path_text = windows_security_path(&path_text);
            path_wide = HSTRING::from(&security_path_text);
            existing_dacl = std::ptr::null_mut();
            security_descriptor = PSECURITY_DESCRIPTOR::default();
            get_result = GetNamedSecurityInfoW(
                PCWSTR(path_wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut existing_dacl),
                None,
                &mut security_descriptor,
            );
        } else {
            path_wide = plain_wide;
        }
        if get_result != WIN32_ERROR(0) {
            return Err(SandboxError::FsDenied(format!(
                "GetNamedSecurityInfoW failed for '{path_text}': {}",
                get_result.0
            )));
        }

        let inheritance = if is_directory {
            ACE_FLAGS(CONTAINER_INHERIT_ACE.0 | OBJECT_INHERIT_ACE.0)
        } else {
            ACE_FLAGS(0)
        };
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access_mask,
            grfAccessMode: mode,
            grfInheritance: inheritance,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: PWSTR(sid.0.cast()),
            },
        };
        let mut updated_dacl: *mut ACL = std::ptr::null_mut();
        let merge_result = SetEntriesInAclW(
            Some(std::slice::from_ref(&entry)),
            (!existing_dacl.is_null()).then_some(existing_dacl.cast_const()),
            &mut updated_dacl,
        );
        if merge_result != WIN32_ERROR(0) {
            let _ = LocalFree(HLOCAL(security_descriptor.0));
            return Err(SandboxError::FsDenied(format!(
                "SetEntriesInAclW failed for '{path_text}': {}",
                merge_result.0
            )));
        }
        let set_result = SetNamedSecurityInfoW(
            PCWSTR(path_wide.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            PSID::default(),
            PSID::default(),
            Some(updated_dacl.cast_const()),
            None,
        );
        let _ = LocalFree(HLOCAL(updated_dacl.cast()));
        let _ = LocalFree(HLOCAL(security_descriptor.0));
        if set_result != WIN32_ERROR(0) {
            return Err(SandboxError::FsDenied(format!(
                "SetNamedSecurityInfoW failed for '{path_text}': {}",
                set_result.0
            )));
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn windows_security_path(path: &str) -> String {
    if path.starts_with(r"\\?\") {
        return path.to_string();
    }
    if let Some(unc) = path.strip_prefix(r"\\") {
        return format!(r"\\?\UNC\{unc}");
    }
    // Drive-letter and other absolute paths are eligible for the extended
    // prefix. Relative paths are left untouched for API compatibility.
    if path.as_bytes().get(1) == Some(&b':') {
        return format!(r"\\?\{path}");
    }
    path.to_string()
}

impl Drop for AppContainerProfile {
    fn drop(&mut self) {
        self.configuration_handles.borrow_mut().clear();
        for grant in self.granted_access.borrow().entries.iter().rev() {
            let sid = match grant.principal {
                GrantPrincipal::AppContainer => self.sid,
                GrantPrincipal::Restricting => self.restricting_sid(),
            };
            if let Err(error) =
                update_path_access(&grant.path, sid, 0, grant.is_directory, REVOKE_ACCESS)
            {
                match grant.principal {
                    GrantPrincipal::AppContainer => {
                        tracing::warn!(path = %grant.path.display(), %error, "failed to revoke AppContainer ACL")
                    }
                    GrantPrincipal::Restricting => {
                        tracing::warn!(path = %grant.path.display(), %error, "failed to revoke restricting SID ACL")
                    }
                }
            }
        }
        self.metadata_protection.borrow_mut().take();
        unsafe {
            if let Err(error) = DeleteAppContainerProfile(&HSTRING::from(&self.name)) {
                tracing::warn!(%error, "failed to delete AppContainer profile");
            }
            let _ = FreeSid(self.sid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_runtime_acl_grant_is_not_authorized_or_scheduled_for_cleanup() {
        let path = Path::new(r"C:\Program Files\PowerShell\7");
        let mut grants = AppliedPathGrants::default();
        let result = grants.apply(path, GrantPrincipal::AppContainer, true, || {
            Err(SandboxError::FsDenied(
                "SetNamedSecurityInfoW failed: 5".into(),
            ))
        });
        assert!(result.is_err());
        assert!(grants.entries.is_empty());
        assert!(!grants.covers_executable(&path.join("pwsh.exe")));
    }

    #[test]
    fn partial_workspace_acl_grant_retains_only_the_applied_principal() {
        let path = Path::new(r"D:\workspace");
        let mut grants = AppliedPathGrants::default();
        grants
            .apply(path, GrantPrincipal::AppContainer, true, || Ok(()))
            .unwrap();
        assert!(
            grants
                .apply(path, GrantPrincipal::Restricting, true, || {
                    Err(SandboxError::FsDenied("second grant failed".into()))
                })
                .is_err()
        );
        assert_eq!(grants.entries.len(), 1);
        assert_eq!(grants.entries[0].principal, GrantPrincipal::AppContainer);
    }

    #[test]
    fn runtime_acl_grant_records_only_its_principal_and_original_path_kind() {
        let directory = Path::new(r"C:\Program Files\PowerShell\7");
        let file = Path::new(r"D:\tools\probe.exe");
        let mut grants = AppliedPathGrants::default();
        grants
            .apply(directory, GrantPrincipal::AppContainer, true, || Ok(()))
            .unwrap();
        grants
            .apply(file, GrantPrincipal::AppContainer, false, || Ok(()))
            .unwrap();
        assert_eq!(grants.entries.len(), 2);
        assert!(
            grants
                .entries
                .iter()
                .all(|grant| grant.principal == GrantPrincipal::AppContainer)
        );
        assert!(grants.entries[0].is_directory);
        assert!(!grants.entries[1].is_directory);
        assert!(grants.covers_executable(&directory.join("pwsh.exe")));
        assert!(grants.covers_executable(file));
        assert!(!grants.covers_executable(&file.join("unrelated.exe")));
        assert!(!grants.covers_executable(Path::new(r"D:\tools\unrelated.exe")));
    }

    fn has_sid_access(path: &Path, sid: PSID) -> bool {
        use windows::Win32::Security::{ACCESS_ALLOWED_ACE, EqualSid, GetAce};
        unsafe {
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            let result = GetNamedSecurityInfoW(
                &HSTRING::from(path.as_os_str()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut dacl),
                None,
                &mut descriptor,
            );
            assert_eq!(result, WIN32_ERROR(0));
            let found = !dacl.is_null()
                && (0..(*dacl).AceCount).any(|index| {
                    let mut ace = std::ptr::null_mut();
                    GetAce(dacl, u32::from(index), &mut ace).unwrap();
                    let allowed = &*ace.cast::<ACCESS_ALLOWED_ACE>();
                    allowed.Header.AceType == 0 // ACCESS_ALLOWED_ACE_TYPE
                        && EqualSid(
                            PSID(std::ptr::addr_of!(allowed.SidStart).cast_mut().cast()),
                            sid,
                        )
                        .is_ok()
                });
            let _ = LocalFree(HLOCAL(descriptor.0));
            found
        }
    }

    fn copied_sid(sid: PSID) -> Vec<u32> {
        unsafe {
            let length = GetLengthSid(sid);
            let mut bytes = vec![0u32; (length as usize).div_ceil(4)];
            CopySid(length, PSID(bytes.as_mut_ptr().cast()), sid).unwrap();
            bytes
        }
    }

    #[test]
    fn workspace_acl_cleanup_preserves_other_live_profiles() {
        let workspace = tempfile::tempdir().unwrap();
        let child = workspace.path().join("file.txt");
        std::fs::write(&child, "workspace data").unwrap();
        let first = AppContainerProfile::for_workspace(workspace.path()).unwrap();
        let second = AppContainerProfile::for_workspace(workspace.path()).unwrap();
        let first_sid = copied_sid(first.sid);
        let first_restricting = copied_sid(first.restricting_sid());
        let second_sid = copied_sid(second.sid);
        let second_restricting = copied_sid(second.restricting_sid());
        first
            .grant_workspace_access(workspace.path(), FsAccessLevel::ReadWrite)
            .unwrap();
        second
            .grant_workspace_access(workspace.path(), FsAccessLevel::ReadOnly)
            .unwrap();
        let first_ids =
            [&first_sid, &first_restricting].map(|bytes| PSID(bytes.as_ptr().cast_mut().cast()));
        let second_ids =
            [&second_sid, &second_restricting].map(|bytes| PSID(bytes.as_ptr().cast_mut().cast()));
        for path in [workspace.path(), child.as_path()] {
            assert!(
                first_ids
                    .iter()
                    .chain(&second_ids)
                    .all(|sid| has_sid_access(path, *sid))
            );
        }
        drop(first);
        for path in [workspace.path(), child.as_path()] {
            assert!(first_ids.iter().all(|sid| !has_sid_access(path, *sid)));
            assert!(second_ids.iter().all(|sid| has_sid_access(path, *sid)));
        }
        drop(second);
        for path in [workspace.path(), child.as_path()] {
            assert!(second_ids.iter().all(|sid| !has_sid_access(path, *sid)));
        }
        assert_eq!(std::fs::read_to_string(child).unwrap(), "workspace data");
    }

    #[test]
    fn executable_acl_cleanup_tracks_only_the_applied_package_sid() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        let executable = runtime.path().join("probe.exe");
        std::fs::write(&executable, "authorization probe").unwrap();
        let profile = AppContainerProfile::for_workspace(workspace.path()).unwrap();
        let sid_bytes = copied_sid(profile.sid);
        let sid = PSID(sid_bytes.as_ptr().cast_mut().cast());
        profile.authorize_executable(&executable).unwrap();
        assert_eq!(profile.granted_access.borrow().entries.len(), 1);
        assert_eq!(
            profile.granted_access.borrow().entries[0].principal,
            GrantPrincipal::AppContainer
        );
        assert!(!profile.granted_access.borrow().entries[0].is_directory);
        assert!(has_sid_access(&executable, sid));
        // A repeated authorization does not install duplicate cleanup entries.
        profile.authorize_executable(&executable).unwrap();
        assert_eq!(profile.granted_access.borrow().entries.len(), 1);
        drop(profile);
        assert!(!has_sid_access(&executable, sid));
    }

    #[test]
    #[ignore = "requires an installed PowerShell 7 runtime"]
    fn installed_powershell_acl_cleanup_has_no_spurious_warnings() {
        struct WarningRecorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl tracing::Subscriber for WarningRecorder {
            fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
                true
            }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
            fn event(&self, event: &tracing::Event<'_>) {
                if event.metadata().level() == &tracing::Level::WARN
                    && event.metadata().target().ends_with("windows_app_container")
                {
                    struct Fields(String);
                    impl tracing::field::Visit for Fields {
                        fn record_debug(
                            &mut self,
                            field: &tracing::field::Field,
                            value: &dyn std::fmt::Debug,
                        ) {
                            use std::fmt::Write;
                            let _ = write!(self.0, "{field}={value:?} ");
                        }
                    }
                    let mut fields = Fields(String::new());
                    event.record(&mut fields);
                    self.0.lock().unwrap().push(fields.0);
                }
            }
        }
        let executable = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap())
            .join("PowerShell/7/pwsh.exe");
        assert!(
            executable.is_file(),
            "PowerShell 7 is required for this live test"
        );
        let warnings = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        tracing::subscriber::with_default(WarningRecorder(warnings.clone()), || {
            let workspace = tempfile::tempdir().unwrap();
            let profile = AppContainerProfile::for_workspace(workspace.path()).unwrap();
            profile
                .grant_workspace_access(workspace.path(), FsAccessLevel::ReadWrite)
                .unwrap();
            profile.authorize_executable(&executable).unwrap();
            // Program Files may reject the optional grant. Only successfully
            // applied package ACEs may join the two workspace cleanup entries.
            assert!(
                profile
                    .granted_access
                    .borrow()
                    .entries
                    .iter()
                    .skip(2)
                    .all(|grant| grant.principal == GrantPrincipal::AppContainer)
            );
            drop(profile);
        });
        let warnings = warnings.lock().unwrap();
        assert!(
            warnings.is_empty(),
            "unexpected ACL cleanup warnings: {warnings:?}"
        );
    }

    #[test]
    fn security_paths_use_the_extended_length_prefix() {
        assert_eq!(
            windows_security_path(r"D:\workspace\node_modules\package\index.d.ts"),
            r"\\?\D:\workspace\node_modules\package\index.d.ts"
        );
        assert_eq!(
            windows_security_path(r"\\server\share\workspace"),
            r"\\?\UNC\server\share\workspace"
        );
        assert_eq!(
            windows_security_path(r"\\?\D:\workspace"),
            r"\\?\D:\workspace"
        );
    }

    #[test]
    fn relative_security_paths_are_not_rewritten() {
        assert_eq!(windows_security_path(r"workspace\src"), r"workspace\src");
    }

    #[test]
    fn windows_security_path_uses_valid_extended_length_prefixes() {
        assert_eq!(
            windows_security_path(r"D:\workspace\node_modules\package\index.d.ts"),
            r"\\?\D:\workspace\node_modules\package\index.d.ts"
        );
        assert_eq!(
            windows_security_path(r"\\server\share\workspace"),
            r"\\?\UNC\server\share\workspace"
        );
        assert_eq!(
            windows_security_path(r"\\?\D:\workspace"),
            r"\\?\D:\workspace"
        );
        assert_eq!(windows_security_path(r"relative\path"), r"relative\path");
    }

    #[test]
    fn workspace_profiles_have_distinct_identities_and_no_network_capabilities() {
        let workspace = std::env::temp_dir().join(format!(
            "poem-app-container-profile-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let first = AppContainerProfile::for_workspace(&workspace).unwrap();
        let second = AppContainerProfile::for_workspace(&workspace).unwrap();

        assert_ne!(first.name(), second.name());
        let capabilities = first.security_capabilities();
        assert_eq!(capabilities.CapabilityCount, 0);
        assert!(capabilities.Capabilities.is_null());
        first
            .grant_workspace_access(&workspace, FsAccessLevel::ReadWrite)
            .unwrap();
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn concurrent_configuration_initialization_keeps_all_launches_pinned() {
        let workspace = tempfile::tempdir().unwrap();
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let workers = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let profile = AppContainerProfile::for_workspace(workspace.path());
                        barrier.wait();
                        let result =
                            profile
                                .as_ref()
                                .map_err(ToString::to_string)
                                .and_then(|profile| {
                                    profile
                                        .protect_runtime_configuration(workspace.path())
                                        .map_err(|error| error.to_string())
                                });
                        // Keep every successful launch pinned until all initializers
                        // have finished, including when another initializer fails.
                        barrier.wait();
                        result.unwrap();
                    })
                })
                .collect::<Vec<_>>();
            for worker in workers {
                worker.join().unwrap();
            }
        });
        for directory in [".poem", ".poemai"] {
            let file = workspace.path().join(directory).join("settings.json");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
            std::fs::write(file, "host access restored").unwrap();
        }
    }
}
