//! Windows 10+ user-mode CSPRNG, backported from getrandom 0.3.4.
//!
//! ProcessPrng avoids the registry and device initialization performed by
//! bcrypt.dll, which can fail before main in an enforcing Windows sandbox.
//! See README.poem.md for provenance and supported-target details.
use crate::Error;
use core::mem::MaybeUninit;

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "bcryptprimitives",
        kind = "raw-dylib",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "bcryptprimitives", kind = "raw-dylib")
)]
extern "system" {
    fn ProcessPrng(data: *mut u8, length: usize) -> core::ffi::c_int;
}

pub fn getrandom_inner(dest: &mut [MaybeUninit<u8>]) -> Result<(), Error> {
    // SAFETY: the buffer is valid for length bytes; ProcessPrng fully initializes
    // it on success. Windows documents TRUE for this Windows 10+ API. Preserve
    // the getrandom initialization contract even if a compatibility layer fails.
    if unsafe { ProcessPrng(dest.as_mut_ptr().cast::<u8>(), dest.len()) } == 1 {
        Ok(())
    } else {
        Err(Error::UNEXPECTED)
    }
}
