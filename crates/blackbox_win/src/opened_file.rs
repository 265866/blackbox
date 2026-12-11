use std::fs::File;

use crate::found::Found;

/// A file the recorder opened in its data directory, and whether the file that was there had to
/// be replaced first.
#[derive(Debug)]
pub struct OpenedFile {
    /// The open file.
    pub file: File,
    /// What was at its path before.
    pub found: Found,
}
