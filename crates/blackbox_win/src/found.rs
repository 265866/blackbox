/// What opening a file in the data directory found at its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// A file that could be used as it was, or none, so a new one was created.
    Kept,
    /// A file someone other than SYSTEM, `TrustedInstaller` or the Administrators group owned,
    /// which was replaced by a new empty one, since nothing in it could be trusted.
    Replaced,
}
