/// Who may change a file the recorder writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAccess {
    /// The file is in a directory of the user's own, and keeps the access it has.
    AsCreated,
    /// The file is in a directory that [`prepare_protected_dir`](crate::prepare_protected_dir)
    /// secured. When it is opened, a file that SYSTEM, `TrustedInstaller` or the Administrators
    /// group owns gets the directory's access list, and a file anyone else owns is replaced by a
    /// new empty one owned by the Administrators group.
    Protected,
}
