use std::ffi::c_void;
use std::os::windows::io::OwnedHandle;
use std::ptr;

use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::win_error::WinError;

/// Whether this process runs with an administrator's full rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevation {
    /// Elevated, as from an elevated prompt or as a service.
    Elevated,
    /// A limited token, as from an ordinary prompt.
    Limited,
}

impl Elevation {
    /// The elevation of this process.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the process token.
    #[expect(unsafe_code, reason = "the process token is read by Win32 calls")]
    pub fn current() -> Result<Self, WinError> {
        use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};

        let mut token = ptr::null_mut();
        // SAFETY: GetCurrentProcess has no preconditions; its pseudo-handle needs no closing.
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: The process handle is valid and `token` receives a new handle.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } == 0 {
            return Err(WinError::last("OpenProcessToken"));
        }
        // SAFETY: OpenProcessToken returned a new handle that nothing else owns.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0;
        let size = u32::try_from(size_of::<TOKEN_ELEVATION>()).unwrap_or(u32::MAX);
        // SAFETY: The buffer is a TOKEN_ELEVATION of `size` bytes, as TokenElevation needs.
        let read = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenElevation,
                (&raw mut elevation).cast::<c_void>(),
                size,
                &raw mut returned,
            )
        };
        if read == 0 {
            return Err(WinError::last("GetTokenInformation"));
        }
        Ok(if elevation.TokenIsElevated == 0 {
            Self::Limited
        } else {
            Self::Elevated
        })
    }
}
