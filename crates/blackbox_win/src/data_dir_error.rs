use std::io;
use std::path::PathBuf;

use crate::win_error::WinError;

/// Why the data directory can't be used.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum DataDirError {
    /// The `ProgramData` variable is missing.
    #[error("the ProgramData environment variable isn't set")]
    NoProgramData,
    /// A Win32 call failed.
    #[error(transparent)]
    Win(WinError),
    /// Reading the directory failed.
    #[error("reading {path:?} failed: {source}")]
    Io {
        /// The directory.
        path: PathBuf,
        /// The error.
        source: io::Error,
    },
    /// The path is a link or a file.
    #[error("{path:?} is a link or a file, not a directory")]
    NotADirectory {
        /// The path.
        path: PathBuf,
    },
    /// Someone other than SYSTEM or the Administrators group owns the directory.
    #[error(
        "{path:?} is owned by someone other than SYSTEM or the Administrators group, so another \
         user could have changed what is in it; delete it from an elevated prompt and start \
         again"
    )]
    UntrustedOwner {
        /// The directory.
        path: PathBuf,
    },
}
