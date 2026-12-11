use crate::win_error::WinError;

/// Why a message table [`SystemMessages`](crate::SystemMessages) reads couldn't be loaded,
/// naming the file.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{file}'s message table can't be read ({source})")]
pub struct MessageFileError {
    /// The file, such as `ntoskrnl.exe`.
    pub file: &'static str,
    /// Why loading it failed.
    pub source: WinError,
}
