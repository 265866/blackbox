use std::io;
use std::path::PathBuf;

use crate::win_error::WinError;

/// Why the data directory can't be used.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum DataDirError {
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
    /// A directory is where the ring or the log goes. Unlike a file or a link, it can't be
    /// replaced by a rename.
    #[error(
        "{path:?} is a directory where blackbox keeps a file; delete it from an elevated prompt \
         and start again"
    )]
    NotAFile {
        /// The path.
        path: PathBuf,
    },
    /// Someone other than SYSTEM, `TrustedInstaller` or the Administrators group owns the
    /// directory.
    #[error(
        "{path:?} is owned by someone other than SYSTEM, TrustedInstaller or the Administrators \
         group, so another user could have changed what is in it; delete it from an elevated \
         prompt and start again"
    )]
    UntrustedOwner {
        /// The directory.
        path: PathBuf,
    },
    /// Someone other than SYSTEM, `TrustedInstaller` or the Administrators group owns the
    /// directory the protected one goes in.
    #[error(
        "{path:?} is owned by someone other than SYSTEM, TrustedInstaller or the Administrators \
         group, so its owner could replace what blackbox puts in it"
    )]
    UntrustedParent {
        /// The directory above.
        path: PathBuf,
    },
}
