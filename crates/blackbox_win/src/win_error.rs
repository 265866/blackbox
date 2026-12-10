use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::io;

/// A Win32, PDH, NVML or NTSTATUS call that failed, with its code.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinError {
    call: &'static str,
    code: u32,
}

impl WinError {
    /// The failure of `call` with `code`.
    pub fn from_code(call: &'static str, code: u32) -> Self {
        Self { call, code }
    }

    /// The failure of `call` with the thread's last Win32 error.
    pub fn last(call: &'static str) -> Self {
        let code = io::Error::last_os_error()
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
            .unwrap_or(0);
        Self { call, code }
    }

    /// The failure of `call` that std reported as `error`.
    pub fn from_io(call: &'static str, error: &io::Error) -> Self {
        let code = error
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
            .unwrap_or(0);
        Self { call, code }
    }

    /// The error as std reports it, for APIs that take an `io::Error`.
    #[must_use]
    pub fn into_io(self) -> io::Error {
        io::Error::from_raw_os_error(i32::try_from(self.code).unwrap_or(i32::MAX))
    }

    /// The code the call returned.
    #[must_use]
    pub fn code(self) -> u32 {
        self.code
    }
}

impl Display for WinError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed with {:#x}", self.call, self.code)?;
        if let Ok(code) = i32::try_from(self.code)
            && self.code < 0x1_0000
        {
            write!(f, ": {}", io::Error::from_raw_os_error(code))?;
        }
        Ok(())
    }
}

impl Error for WinError {}
