use std::ptr;

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    ACL, GetSecurityDescriptorDacl, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
};

use crate::wide;
use crate::win_error::WinError;

/// A security descriptor built from SDDL, freed when dropped.
#[derive(Debug)]
pub(crate) struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    #[expect(
        unsafe_code,
        reason = "the security descriptor is built by a Win32 call"
    )]
    pub(crate) fn try_new(sddl: &str) -> Result<Self, WinError> {
        let sddl = wide::wide(sddl.as_ref());
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `sddl` is a NUL-terminated wide string and `descriptor` receives a
        // LocalAlloc'd descriptor that `Drop` frees.
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        };
        if converted == 0 {
            return Err(WinError::last(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW",
            ));
        }
        Ok(Self(descriptor))
    }

    /// Attributes that give a new object this descriptor, valid while `self` lives.
    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    /// The access list, which points into the descriptor.
    #[expect(unsafe_code, reason = "GetSecurityDescriptorDacl is a Win32 call")]
    pub(crate) fn dacl(&self) -> Result<*const ACL, WinError> {
        let mut present = 0;
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut defaulted = 0;
        // SAFETY: The descriptor is valid while `self` lives; the outputs are plain values.
        let read = unsafe {
            GetSecurityDescriptorDacl(self.0, &raw mut present, &raw mut dacl, &raw mut defaulted)
        };
        if read == 0 || present == 0 {
            return Err(WinError::last("GetSecurityDescriptorDacl"));
        }
        Ok(dacl)
    }
}

impl Drop for Descriptor {
    #[expect(unsafe_code, reason = "LocalFree is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: The descriptor was allocated by the conversion in `try_new` and nothing uses
        // it after this.
        unsafe { LocalFree(self.0) };
    }
}
