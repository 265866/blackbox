use std::fs::OpenOptions;
use std::io;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};

use crate::file_access::FileAccess;
use crate::opened_file::OpenedFile;
use crate::{data_dir, ring_file};

/// Opens the log at `path` to append to, creating it, the way the ring is opened: a link is
/// opened itself rather than followed, and refused, as is a file with a second name, so a link
/// planted in the data directory can't point the service's writes elsewhere. With
/// [`FileAccess::Protected`], a log someone other than SYSTEM, `TrustedInstaller` or the
/// Administrators group owns is replaced by a new empty one first, as
/// [`Found::Replaced`](crate::Found::Replaced) reports. No one else may write to or delete it
/// while it is open.
///
/// # Errors
///
/// Returns an error when the file can't be opened, is a link or has a second name, is open
/// elsewhere for writing, or can't be checked, given its access list or replaced.
pub fn open_log_file(path: &Path, access: FileAccess) -> io::Result<OpenedFile> {
    use std::os::windows::fs::OpenOptionsExt as _;

    data_dir::open_in_data_dir(
        path,
        access,
        |path| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
        },
        |file| ring_file::check_single_plain_file(file, path).map_err(io::Error::other),
        io::Error::other,
    )
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::{env, process};

    use crate::file_access::FileAccess;

    #[test]
    fn a_plain_log_opens_and_a_hard_linked_one_is_refused() {
        let dir = env::temp_dir().join(format!("blackbox-log-file-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        fs::create_dir(&dir).expect("a test directory");
        let log = dir.join("blackbox.log");
        let mut file = super::open_log_file(&log, FileAccess::AsCreated)
            .expect("a new log opens")
            .file;
        writeln!(file, "a line").expect("the log is writable");
        drop(file);
        super::open_log_file(&log, FileAccess::AsCreated).expect("an existing plain log opens");

        let elsewhere = dir.join("elsewhere.txt");
        fs::write(&elsewhere, "not a log").expect("a file to link to");
        let planted = dir.join("planted.log");
        fs::hard_link(&elsewhere, &planted).expect("a second name for it");
        let error = super::open_log_file(&planted, FileAccess::AsCreated)
            .expect_err("a second name is refused");
        assert!(
            error.to_string().contains("is a link or has a second name"),
            "{error}"
        );
        assert_eq!(
            fs::read_to_string(&elsewhere).expect("readable"),
            "not a log",
            "nothing was written through the link"
        );
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_log_someone_else_holds_open_for_writing_is_refused() {
        let dir = env::temp_dir().join(format!("blackbox-log-held-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        fs::create_dir(&dir).expect("a test directory");
        let log = dir.join("blackbox.log");
        let held = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .expect("another writer opens it first");
        assert!(
            super::open_log_file(&log, FileAccess::AsCreated).is_err(),
            "that writer could keep writing after the access list is reset"
        );
        drop(held);
        super::open_log_file(&log, FileAccess::AsCreated).expect("free once it closes");
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}
