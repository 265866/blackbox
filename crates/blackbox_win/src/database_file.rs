use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};

use crate::file_access::FileAccess;
use crate::found::Found;
use crate::{data_dir, ring_file};

/// The files `SQLite` may keep beside a database, by the suffix it adds to the database's name.
const SIDE_FILES: [&str; 3] = ["-journal", "-wal", "-shm"];

/// Makes the incident database at `path`, and the journal files `SQLite` keeps beside it, safe
/// for `SQLite` to open by name, as [`FileAccess`] says for `access`.
///
/// `SQLite` opens its files by name, not through a handle this crate checked, so the checks
/// happen first. With [`FileAccess::Protected`], the database is handled as the ring and the
/// log are: created owned by the Administrators group, kept and given the directory's access
/// list when a trusted owner owns it, and replaced by a new empty file otherwise; a link, a
/// file with a second name, and a file another program holds open for writing are refused. A
/// journal file a trusted owner doesn't own is replaced by an empty one, which `SQLite` reads
/// as no journal, so a journal planted before the directory was secured can't be replayed into
/// the database. Users can't add files to a protected directory, so nothing can be swapped in
/// between the checks and `SQLite`'s open. A directory of the user's own is left as it is.
///
/// # Errors
///
/// Returns an error when a file can't be created, checked, given its access list or replaced,
/// is a link, has a second name, or is held open for writing elsewhere.
pub fn prepare_database_file(path: &Path, access: FileAccess) -> io::Result<Found> {
    use std::os::windows::fs::OpenOptionsExt as _;

    if access == FileAccess::AsCreated {
        return Ok(Found::Kept);
    }
    let opened = data_dir::open_in_data_dir(
        path,
        access,
        |path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
        },
        |file| ring_file::check_single_plain_file(file, path).map_err(io::Error::other),
        io::Error::other,
    )?;
    let mut found = opened.found;
    if found == Found::Replaced {
        tracing::warn!(
            path = %path.display(),
            "the incident database was owned by someone other than SYSTEM, TrustedInstaller or \
             the Administrators group, so it was replaced by an empty one"
        );
    }
    drop(opened.file);
    for suffix in SIDE_FILES {
        let side = side_file(path, suffix);
        if data_dir::is_file_or_link(&side).map_err(io::Error::other)?
            && !data_dir::is_trusted_link_owner(&side).map_err(io::Error::other)?
        {
            data_dir::replace_with_new(&side, data_dir::PROTECTED_FILE_SDDL)
                .map_err(io::Error::other)?;
            tracing::warn!(
                path = %side.display(),
                "a database journal file was owned by someone other than SYSTEM, \
                 TrustedInstaller or the Administrators group, so it was replaced by an empty one"
            );
            found = Found::Replaced;
        }
    }
    Ok(found)
}

/// The file `SQLite` names by adding `suffix` to the database's name.
fn side_file(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::file_access::FileAccess;
    use crate::found::Found;

    #[test]
    fn journal_files_are_named_as_sqlite_names_them() {
        assert_eq!(
            super::side_file(Path::new(r"C:\data\blackbox.db"), "-journal"),
            Path::new(r"C:\data\blackbox.db-journal"),
            "the suffix goes after the extension"
        );
    }

    #[test]
    fn a_directory_of_the_users_own_is_left_alone() {
        assert_eq!(
            super::prepare_database_file(
                Path::new(r"C:\no\such\blackbox.db"),
                FileAccess::AsCreated
            )
            .expect("nothing to check"),
            Found::Kept,
            "kept as it is"
        );
    }
}
