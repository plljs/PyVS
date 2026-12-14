use crate::error::SandboxError;
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, SetEntriesInAclW, TRUSTEE_IS_SID,
    TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACE_FLAGS, CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE,
    GetTokenInformation, IsTokenRestricted, LUA_TOKEN, PSID, SID_AND_ATTRIBUTES,
    SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL,
    TOKEN_DUPLICATE, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TokenDefaultDacl, WinWorldSid,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// 检测 Windows 受限令牌后端是否可用。
///
/// 通过尝试创建受限令牌来检测后端可用性。
/// 如果成功创建，说明 Windows API 支持受限令牌功能。
#[allow(dead_code)]
pub fn is_restricted_token_available() -> bool {
    RestrictedToken::create().is_ok()
}

pub(crate) struct RestrictedToken {
    handle: HANDLE,
}

impl RestrictedToken {
    pub(crate) fn create() -> Result<Self, SandboxError> {
        Self::create_with_sid(None)
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.handle
    }

    pub(crate) fn grant_default_object_access(&self, sid: PSID) -> Result<(), SandboxError> {
        grant_default_object_access(self.handle, sid)
    }

    pub(crate) fn create_with_sid(extra: Option<PSID>) -> Result<Self, SandboxError> {
        unsafe {
            let mut process_token = HANDLE::default();
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT,
                &mut process_token,
            )
            .map_err(|error| {
                SandboxError::BackendNotAvailable(format!(
                    "OpenProcessToken failed for restricted-token sandbox: {error:?}"
                ))
            })?;
            let original = TokenHandle(process_token);

            let mut users_sid_buffer = vec![0_u8; 68];
            let mut users_sid_size = users_sid_buffer.len() as u32;
            let users_sid = PSID(users_sid_buffer.as_mut_ptr().cast());
            CreateWellKnownSid(WinWorldSid, None, users_sid, &mut users_sid_size).map_err(
                |error| {
                    SandboxError::BackendNotAvailable(format!(
                        "CreateWellKnownSid failed for restricted-token sandbox: {error:?}"
                    ))
                },
            )?;
            let restricted_sids = [SID_AND_ATTRIBUTES {
                Sid: extra.unwrap_or(users_sid),
                Attributes: 0,
            }];
            // Writes must pass this launch's unique principal alone. Including
            // the desktop user/groups would let a child remove a deny-only SID
            // by creating another restricted token with those allowed groups.
            // Read access remains constrained by the AppContainer package.
            let flags = DISABLE_MAX_PRIVILEGE
                | LUA_TOKEN
                | if extra.is_some() {
                    windows::Win32::Security::WRITE_RESTRICTED
                } else {
                    windows::Win32::Security::CREATE_RESTRICTED_TOKEN_FLAGS(0)
                };
            let mut restricted_token = HANDLE::default();
            let result = CreateRestrictedToken(
                process_token,
                flags,
                None,
                None,
                Some(&restricted_sids),
                &mut restricted_token,
            );
            result.map_err(|error| {
                SandboxError::BackendNotAvailable(format!(
                    "CreateRestrictedToken failed: {error:?}"
                ))
            })?;
            drop(original);

            if IsTokenRestricted(restricted_token).is_err() {
                let _ = CloseHandle(restricted_token);
                return Err(SandboxError::BackendNotAvailable(
                    "CreateRestrictedToken returned a token that Windows does not report as restricted"
                        .to_string(),
                ));
            }

            let token = Self {
                handle: restricted_token,
            };
            if let Some(sid) = extra {
                grant_default_object_access(token.handle, sid)?;
            }
            Ok(token)
        }
    }
}

/// New kernel objects must be usable by the write-restricted principal too.
/// The inherited desktop-user DACL alone fails the second access check during
/// process initialization (STATUS_DLL_INIT_FAILED). Change only this token's
/// default for newly created objects, preserving the filesystem ACL boundary.
fn grant_default_object_access(token: HANDLE, sid: PSID) -> Result<(), SandboxError> {
    unsafe {
        let current = token_information(token, TokenDefaultDacl)?;
        let current = &*current.as_ptr().cast::<TOKEN_DEFAULT_DACL>();
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_ALL.0,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: ACE_FLAGS(0),
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: windows::core::PWSTR(sid.0.cast()),
            },
        };
        let mut acl = std::ptr::null_mut();
        let status = SetEntriesInAclW(Some(&[entry]), Some(current.DefaultDacl), &mut acl);
        if status.0 != 0 {
            return Err(SandboxError::BackendNotAvailable(format!(
                "cannot build restricted-token default DACL: {status:?}"
            )));
        }
        let default_dacl = TOKEN_DEFAULT_DACL { DefaultDacl: acl };
        let result = SetTokenInformation(
            token,
            TokenDefaultDacl,
            &default_dacl as *const _ as *const _,
            std::mem::size_of::<TOKEN_DEFAULT_DACL>() as u32,
        );
        let _ = LocalFree(HLOCAL(acl.cast()));
        result.map_err(|error| {
            SandboxError::BackendNotAvailable(format!(
                "cannot set restricted-token default DACL: {error}"
            ))
        })
    }
}

pub(crate) struct TokenHandle(pub(crate) HANDLE);
impl Drop for TokenHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub(crate) fn token_information(
    token: HANDLE,
    class: TOKEN_INFORMATION_CLASS,
) -> Result<Vec<usize>, SandboxError> {
    unsafe {
        let mut length = 0;
        let _ = GetTokenInformation(token, class, None, 0, &mut length);
        if length == 0 {
            return Err(SandboxError::BackendNotAvailable(
                "token information is unavailable".into(),
            ));
        }
        let mut storage = vec![0usize; (length as usize).div_ceil(std::mem::size_of::<usize>())];
        GetTokenInformation(
            token,
            class,
            Some(storage.as_mut_ptr().cast()),
            length,
            &mut length,
        )
        .map_err(|e| {
            SandboxError::BackendNotAvailable(format!("cannot read sandbox token information: {e}"))
        })?;
        Ok(storage)
    }
}

impl Drop for RestrictedToken {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_token_is_reported_as_restricted() {
        let token = RestrictedToken::create().expect("restricted token should be available");
        unsafe {
            assert!(IsTokenRestricted(token.handle).is_ok());
        }
    }
}
