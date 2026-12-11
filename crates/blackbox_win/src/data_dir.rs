use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::os::windows::io::OwnedHandle;
use std::path::{self, Path, PathBuf};
use std::{fs, io, mem, ptr, slice};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, GetSecurityInfo, SE_FILE_OBJECT,
    SetNamedSecurityInfoW, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO,
    FILE_RENAME_INFO_0, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfoEx,
    READ_CONTROL, ReOpenFile, SetFileInformationByHandle, WRITE_DAC,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::WindowsProgramming::{
    FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows_sys::core::{GUID, PWSTR};

use crate::data_dir_error::DataDirError;
use crate::descriptor::Descriptor;
use crate::file_access::FileAccess;
use crate::found::Found;
use crate::opened_file::OpenedFile;
use crate::wide;
use crate::win_error::WinError;

/// The directory the service keeps its ring and log in: `%ProgramData%\blackbox`.
///
/// # Errors
///
/// Returns an error when Windows can't say where `%ProgramData%` is.
pub fn program_data_dir() -> Result<PathBuf, DataDirError> {
    Ok(known_folder(&FOLDERID_ProgramData)?.join("blackbox"))
}

/// The directory `install` copies the executable the service runs to:
/// `%ProgramFiles%\blackbox`.
///
/// # Errors
///
/// Returns an error when Windows can't say where `%ProgramFiles%` is.
pub fn program_files_dir() -> Result<PathBuf, DataDirError> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join("blackbox"))
}

/// The `Program Files` folders, 64-bit and 32-bit, which only an administrator can change.
#[must_use]
pub(crate) fn program_files_roots() -> Vec<PathBuf> {
    [&FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86]
        .into_iter()
        .filter_map(|id| known_folder(id).ok())
        .collect()
}

/// The path of the known folder `id`, from the machine's settings rather than an environment
/// variable, which a user can set for their elevated processes too.
#[expect(unsafe_code, reason = "SHGetKnownFolderPath is a Win32 call")]
fn known_folder(id: &GUID) -> Result<PathBuf, DataDirError> {
    use std::os::windows::ffi::OsStringExt as _;

    let mut path: PWSTR = ptr::null_mut();
    // SAFETY: `id` is a live GUID and `path` receives a CoTaskMemAlloc'd string, or null, that
    // is freed below.
    let status = unsafe {
        SHGetKnownFolderPath(
            id,
            KF_FLAG_DEFAULT.cast_unsigned(),
            ptr::null_mut(),
            &raw mut path,
        )
    };
    let result = if status < 0 || path.is_null() {
        Err(DataDirError::Win(WinError::from_code(
            "SHGetKnownFolderPath",
            status.cast_unsigned(),
        )))
    } else {
        // SAFETY: On success `path` is a NUL-terminated string.
        Ok(PathBuf::from(OsString::from_wide(unsafe {
            nul_terminated(path)
        })))
    };
    // SAFETY: The string was allocated by SHGetKnownFolderPath, which says to free it even when
    // it fails, and isn't used after this.
    unsafe { CoTaskMemFree(path.cast()) };
    result
}

/// The units of the NUL-terminated string at `text`, without the NUL.
///
/// # Safety
///
/// `text` points at a NUL-terminated UTF-16 string that outlives the returned slice.
#[expect(unsafe_code, reason = "the string is read through a raw pointer")]
unsafe fn nul_terminated<'text>(text: *const u16) -> &'text [u16] {
    let mut len = 0;
    loop {
        // SAFETY: The caller promises a NUL at or after `len`, so this stays in the string.
        let unit = unsafe { text.add(len) };
        // SAFETY: As above, the unit is part of the string.
        if unsafe { unit.read() } == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: The `len` units before the NUL were just read.
    unsafe { slice::from_raw_parts(text, len) }
}

/// Creates `path` readable by users but writable only by SYSTEM and administrators, or checks
/// that the directory already there is owned by one of them and isn't a link; then replaces its
/// access list with that one.
///
/// The service runs as SYSTEM and writes its ring and log here, so a directory a user could
/// change would let that user point the service's writes at another file, and the directory
/// above must be owned by SYSTEM, `TrustedInstaller` or the Administrators group, or its owner
/// could swap this one out. Replacing the access list each time takes back write access that an
/// older version or another tool left on the directory and on each file that inherits from it.
/// A file with an access list of its own, or another owner, keeps them, so the ring and the log
/// are checked again when they are opened, before the recorder writes them.
///
/// # Errors
///
/// Returns an error when the directory above is owned by someone else, or the directory can't
/// be created, is a link, is owned by someone else, or its access list can't be replaced.
pub fn prepare_protected_dir(path: &Path) -> Result<(), DataDirError> {
    prepare_dir(path, PROTECTED_DIR_SDDL)
}

/// Creates `path` for files only SYSTEM and administrators may read or change, such as the
/// crash archive's copies of dumps, which hold kernel memory, under the same checks as
/// [`prepare_protected_dir`], and replaces its access list with that one.
///
/// # Errors
///
/// Returns an error as [`prepare_protected_dir`] does.
pub fn prepare_private_dir(path: &Path) -> Result<(), DataDirError> {
    prepare_dir(path, PRIVATE_DIR_SDDL)
}

/// Whether SYSTEM, `TrustedInstaller` or the Administrators group owns `path`, whose owner only
/// an administrator can have set.
///
/// # Errors
///
/// Returns an error when the owner can't be read, such as without the right to read its
/// security descriptor.
pub fn has_trusted_owner(path: &Path) -> Result<bool, DataDirError> {
    Ok(is_trusted_owner(&owner_sid(path)?))
}

fn prepare_dir(path: &Path, sddl: &str) -> Result<(), DataDirError> {
    use std::os::windows::fs::MetadataExt as _;

    let parent = path.parent().ok_or_else(|| DataDirError::NotADirectory {
        path: path.to_owned(),
    })?;
    if !is_trusted_owner(&owner_sid(parent)?) {
        return Err(DataDirError::UntrustedParent {
            path: parent.to_owned(),
        });
    }
    create_protected(path, sddl)?;
    let metadata = fs::symlink_metadata(path).map_err(|source| DataDirError::Io {
        path: path.to_owned(),
        source,
    })?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !metadata.is_dir() {
        return Err(DataDirError::NotADirectory {
            path: path.to_owned(),
        });
    }
    if !is_trusted_owner(&owner_sid(path)?) {
        return Err(DataDirError::UntrustedOwner {
            path: path.to_owned(),
        });
    }
    apply_protected(path, sddl)
}

/// The protected directories' owner and access: owned by the Administrators group, with full
/// control for SYSTEM (S-1-5-18) and Administrators (S-1-5-32-544), read and execute for Users
/// (S-1-5-32-545), inherited by everything in it, and nothing inherited from the directory above,
/// such as `%ProgramData%`, where users may create files. The owner is set so that an
/// administrator whose new objects Windows would otherwise give to their own account, under the
/// "object creator" default-owner policy, still creates a directory the owner check accepts.
const PROTECTED_DIR_SDDL: &str =
    "O:BAD:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)(A;OICI;0x1200a9;;;S-1-5-32-545)";

/// A private directory's owner and access: as [`PROTECTED_DIR_SDDL`], without the read access
/// for Users.
const PRIVATE_DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)";

/// A protected directory's files: owned by the Administrators group, with the access list the
/// directory passes on, and nothing else.
pub(crate) const PROTECTED_FILE_SDDL: &str =
    "O:BAD:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;0x1200a9;;;S-1-5-32-545)";

/// Opens the file at `path` in the data directory with `open`, refusing it when `check` does,
/// after making sure it is a file only SYSTEM and administrators could have changed when
/// `access` is [`FileAccess::Protected`].
///
/// There a missing file is created owned by the Administrators group with
/// [`PROTECTED_FILE_SDDL`]. A file that SYSTEM, `TrustedInstaller` or the Administrators group
/// owns is kept, and gets that access list again. A file or link anyone else owns is replaced by
/// a new empty file before it is opened, since its owner may change its access list whenever
/// they like and a handle they opened earlier keeps the rights it was opened with, so resetting
/// its owner and access list would not stop them writing to it. Their handles stay on the old
/// file, which no longer has a name, so nothing they write through them reaches the new one, and
/// a handle of theirs that denies writers doesn't stop the replacement. A file whose owner can't
/// be read, since its access list leaves SYSTEM out, and a link to a directory are replaced the
/// same way. A directory at that name is refused, since nothing can be renamed over it.
///
/// `secure_error` turns a failure to create, check, reset or replace the file into `E`.
pub(crate) fn open_in_data_dir<E>(
    path: &Path,
    access: FileAccess,
    open: impl Fn(&Path) -> Result<File, E>,
    check: impl Fn(&File) -> Result<(), E>,
    secure_error: impl Fn(DataDirError) -> E,
) -> Result<OpenedFile, E> {
    if access == FileAccess::AsCreated {
        let file = open(path)?;
        check(&file)?;
        return Ok(OpenedFile {
            file,
            found: Found::Kept,
        });
    }
    let found = secure_in_place(path, PROTECTED_FILE_SDDL).map_err(&secure_error)?;
    let file = open(path)?;
    if !is_trusted_owner(&handle_owner_sid(&file).map_err(&secure_error)?) {
        return Err(secure_error(DataDirError::UntrustedOwner {
            path: path.to_owned(),
        }));
    }
    check(&file)?;
    if found == Found::Kept {
        reset_dacl(&file).map_err(&secure_error)?;
    }
    Ok(OpenedFile { file, found })
}

/// Makes the file at `path` one only SYSTEM and administrators could have changed: creates it
/// with the owner and access list `sddl` describes when nothing is there, keeps a file a trusted
/// owner owns, and replaces anything else but a directory with a new empty file.
///
/// It first removes any temporary file of [`replace_with_new`]'s for `path` that a crash left
/// behind.
fn secure_in_place(path: &Path, sddl: &str) -> Result<Found, DataDirError> {
    remove_stale_temporaries(path);
    if !is_file_or_link(path)? {
        create_if_missing(path, sddl)?;
    }
    if is_trusted_link_owner(path)? {
        Ok(Found::Kept)
    } else {
        replace_with_new(path, sddl)?;
        Ok(Found::Replaced)
    }
}

/// Whether a file or a link, a link to a directory included, is at `path`, rather than nothing.
/// Creating a file over a link to a directory is refused for access rather than as an existing
/// file, so it is looked for first.
///
/// # Errors
///
/// Fails when a directory, not a link to one, is at `path`: a file can't be renamed over it, so
/// it can't be replaced as a file or link can.
pub(crate) fn is_file_or_link(path: &Path) -> Result<bool, DataDirError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Err(DataDirError::NotAFile {
            path: path.to_owned(),
        }),
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(DataDirError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Whether SYSTEM, `TrustedInstaller` or the Administrators group owns what is at `path`, a link
/// itself rather than what it points to.
///
/// The owner is read through a handle that may only read it, so it never conflicts with another
/// handle's sharing, such as a writer's that denies other writers. An owner may read its
/// object's security unless an entry for the owner itself in the access list says otherwise,
/// and the service runs as SYSTEM, a member of Administrators, so an open refused for access
/// means a file it can't trust, such as one whose access list leaves SYSTEM out. A link to a
/// directory refuses the open too, since it isn't opened as a directory; it can only point
/// elsewhere, so it is never kept. Either is replaced.
pub(crate) fn is_trusted_link_owner(path: &Path) -> Result<bool, DataDirError> {
    use std::os::windows::fs::OpenOptionsExt as _;

    let opened = OpenOptions::new()
        .access_mode(READ_CONTROL)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path);
    match opened {
        Ok(file) => Ok(is_trusted_owner(&handle_owner_sid(&file)?)),
        Err(source) if source.raw_os_error() == i32::try_from(ERROR_ACCESS_DENIED).ok() => {
            Ok(false)
        }
        Err(source) => Err(DataDirError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Creates an empty file at `path` with the owner and access list `sddl` describes, unless
/// something, a link included, is there already.
fn create_if_missing(path: &Path, sddl: &str) -> Result<(), DataDirError> {
    match create_new_file(path, sddl, 0) {
        Ok(_) => Ok(()),
        Err(error) if error.code() == ERROR_FILE_EXISTS => Ok(()),
        Err(error) => Err(DataDirError::Win(error)),
    }
}

/// Puts a new empty file with the owner and access list `sddl` describes in place of whatever
/// is at `path`, a link included.
///
/// The new file is created under a name no one can have taken first, and renamed over `path`
/// through its handle with POSIX semantics, so the old file loses its name even while others
/// hold it open, and their handles keep working on a file no one can open again.
pub(crate) fn replace_with_new(path: &Path, sddl: &str) -> Result<(), DataDirError> {
    use std::hash::{BuildHasher as _, RandomState};

    let io_error = |source| DataDirError::Io {
        path: path.to_owned(),
        source,
    };
    let path = path::absolute(path).map_err(io_error)?;
    let name = path
        .file_name()
        .ok_or_else(|| DataDirError::NotADirectory { path: path.clone() })?;
    let mut temporary = name.to_owned();
    temporary.push(format!(
        ".{:0width$x}{TEMPORARY_SUFFIX}",
        RandomState::new().hash_one(&path),
        width = TEMPORARY_DIGITS
    ));
    let temporary = path.with_file_name(temporary);
    let new = create_new_file(&temporary, sddl, DELETE).map_err(DataDirError::Win)?;
    rename_over(&new, &path).map_err(|error| {
        drop(new);
        if let Err(cleanup) = fs::remove_file(&temporary) {
            tracing::warn!(
                path = %temporary.display(),
                error = %cleanup,
                "the new file that couldn't replace the old one couldn't be removed"
            );
        }
        DataDirError::Win(error)
    })
}

/// The number of hexadecimal digits in a temporary file's random part.
const TEMPORARY_DIGITS: usize = 16;

/// What a temporary file's name ends with.
const TEMPORARY_SUFFIX: &str = ".new";

/// Whether `candidate` is the name [`replace_with_new`] gives its temporary file for the file
/// named `name`: `name`, a dot, [`TEMPORARY_DIGITS`] lowercase hexadecimal digits and
/// [`TEMPORARY_SUFFIX`].
fn is_temporary_for(candidate: &OsStr, name: &OsStr) -> bool {
    let (Some(candidate), Some(name)) = (candidate.to_str(), name.to_str()) else {
        return false;
    };
    candidate
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(TEMPORARY_SUFFIX))
        .is_some_and(|digits| {
            digits.len() == TEMPORARY_DIGITS
                && digits
                    .bytes()
                    .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Removes the temporary files [`replace_with_new`] made for `path` and a crash left behind,
/// before it could rename them, logging what it removes and what it can't. Only names of that
/// exact form are touched, and a link of that name is removed itself, not what it points to.
fn remove_stale_temporaries(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(
                dir = %dir.display(),
                %error,
                "the directory couldn't be listed to remove leftover temporary files"
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(
                    dir = %dir.display(),
                    %error,
                    "an entry couldn't be read while looking for leftover temporary files"
                );
                continue;
            }
        };
        if !is_temporary_for(&entry.file_name(), name) {
            continue;
        }
        let stale = entry.path();
        match fs::remove_file(&stale) {
            Ok(()) => tracing::info!(path = %stale.display(), "removed a leftover temporary file"),
            Err(error) => tracing::warn!(
                path = %stale.display(),
                %error,
                "a leftover temporary file couldn't be removed"
            ),
        }
    }
}

/// Creates the file `path`, which must not exist yet, not even as a link, with the owner and
/// access list `sddl` describes, and returns a handle with `access` to it.
#[expect(unsafe_code, reason = "CreateFileW is a Win32 call")]
fn create_new_file(path: &Path, sddl: &str, access: u32) -> Result<OwnedHandle, WinError> {
    use std::os::windows::io::FromRawHandle as _;

    let descriptor = Descriptor::try_new(sddl)?;
    let attributes = descriptor.attributes();
    let wide_path = wide::wide(path.as_os_str());
    // SAFETY: The path is NUL-terminated and the attributes point at a valid descriptor that
    // outlives the call.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &raw const attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(WinError::last("CreateFileW"));
    }
    // SAFETY: CreateFileW returned a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Renames the file `handle` refers to as `target`, replacing what is there even while others
/// hold it open.
#[expect(
    unsafe_code,
    reason = "the rename is a Win32 call on a structure of variable length"
)]
fn rename_over(handle: &OwnedHandle, target: &Path) -> Result<(), WinError> {
    use std::os::windows::io::AsRawHandle as _;

    let units = nt_path(target);
    let name_offset = mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = name_offset + (units.len() + 1) * size_of::<u16>();
    let mut buffer = vec![0_u64; bytes.div_ceil(size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let header = FILE_RENAME_INFO {
        Anonymous: FILE_RENAME_INFO_0 {
            Flags: FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS,
        },
        RootDirectory: ptr::null_mut(),
        FileNameLength: u32::try_from(units.len() * size_of::<u16>()).unwrap_or(u32::MAX),
        FileName: [0],
    };
    // SAFETY: The buffer is aligned for FILE_RENAME_INFO and holds at least its header.
    unsafe { info.write(header) };
    let name = info.wrapping_byte_add(name_offset).cast::<u16>();
    // SAFETY: The buffer holds `bytes` bytes, room for the name after the header and its NUL,
    // which the zeroed buffer already has.
    unsafe { ptr::copy_nonoverlapping(units.as_ptr(), name, units.len()) };
    // SAFETY: The handle may delete the file, as a rename needs, and the buffer holds the
    // structure and its name.
    let renamed = unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileRenameInfoEx,
            info.cast_const().cast(),
            u32::try_from(bytes).unwrap_or(u32::MAX),
        )
    };
    if renamed == 0 {
        return Err(WinError::last("SetFileInformationByHandle"));
    }
    Ok(())
}

/// The absolute `path` in the form Windows's kernel reads, such as
/// `\??\C:\ProgramData\blackbox\ring.bin`, which a rename by handle needs.
fn nt_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;

    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    let text = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    let rest = if let Some(rest) = path.strip_prefix(text(r"\\?\").as_slice()) {
        rest.to_vec()
    } else if let Some(rest) = path.strip_prefix(text(r"\\").as_slice()) {
        [text(r"UNC\"), rest.to_vec()].concat()
    } else {
        path
    };
    [text(r"\??\"), rest].concat()
}

/// Gives the opened `file` the access list of [`PROTECTED_FILE_SDDL`], through a second handle
/// to the same file that may change it, so no other file can be swapped in by name.
///
/// It is called only for a file a trusted owner owns. Under `%ProgramData%` no user gets the right
/// to change such a file's access list from the directories above: users may only add to
/// directories there, and the creator's full control goes to the trusted owner. A file that
/// inherits from this directory already has its list, since the directory's list is replaced on
/// every start. So this matters only for a file given a list of its own by an administrator or a
/// tool running as one, which may have let users write to it.
#[expect(
    unsafe_code,
    reason = "the file is reopened and its security set by Win32 calls"
)]
fn reset_dacl(file: &File) -> Result<(), DataDirError> {
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};

    let descriptor = Descriptor::try_new(PROTECTED_FILE_SDDL).map_err(DataDirError::Win)?;
    let dacl = descriptor.dacl().map_err(DataDirError::Win)?;
    // SAFETY: `file` is an open file handle; the new handle asks only to read and change the
    // access list, which SetSecurityInfo reads before it writes, shares everything `file` may
    // do, and is owned below.
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(DataDirError::Win(WinError::last("ReOpenFile")));
    }
    // SAFETY: ReOpenFile returned a new handle that nothing else owns.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    // SAFETY: The handle may change the access list, and `dacl` points into `descriptor`, which
    // outlives the call; only the access list is set.
    let status = unsafe {
        SetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            ptr::null(),
        )
    };
    if status != 0 {
        return Err(DataDirError::Win(WinError::from_code(
            "SetSecurityInfo",
            status,
        )));
    }
    Ok(())
}

/// Creates `path`, with no other user able to write to it.
#[expect(unsafe_code, reason = "CreateDirectoryW is a Win32 call")]
fn create_protected(path: &Path, sddl: &str) -> Result<(), DataDirError> {
    let descriptor = Descriptor::try_new(sddl).map_err(DataDirError::Win)?;
    let attributes = descriptor.attributes();
    let wide_path = wide::wide(path.as_os_str());
    // SAFETY: The path is NUL-terminated and the attributes point at a valid descriptor.
    let created = unsafe { CreateDirectoryW(wide_path.as_ptr(), &raw const attributes) };
    let error = WinError::last("CreateDirectoryW");
    if created == 0 && error.code() != ERROR_ALREADY_EXISTS {
        return Err(DataDirError::Win(error));
    }
    Ok(())
}

/// Replaces the access list of `path` with the protected one, which nothing above it adds to.
/// Windows passes it on to everything in the directory.
#[expect(unsafe_code, reason = "SetNamedSecurityInfoW is a Win32 call")]
fn apply_protected(path: &Path, sddl: &str) -> Result<(), DataDirError> {
    let descriptor = Descriptor::try_new(sddl).map_err(DataDirError::Win)?;
    let dacl = descriptor.dacl().map_err(DataDirError::Win)?;
    let wide_path = wide::wide(path.as_os_str());
    // SAFETY: The path is NUL-terminated and `dacl` points into `descriptor`, which outlives
    // the call; no owner, group or audit list is set.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            ptr::null(),
        )
    };
    if status != 0 {
        return Err(DataDirError::Win(WinError::from_code(
            "SetNamedSecurityInfoW",
            status,
        )));
    }
    Ok(())
}

/// The owners whose directories only an administrator can change: SYSTEM, the Administrators
/// group and `TrustedInstaller`, which owns `%ProgramFiles%`.
const TRUSTED_OWNERS: [&str; 3] = [
    "S-1-5-18",
    "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
];

/// Whether the owner whose SID is `sid`, in its `S-1-...` form, is one of [`TRUSTED_OWNERS`].
fn is_trusted_owner(sid: &str) -> bool {
    TRUSTED_OWNERS.contains(&sid)
}

/// The SID of the owner of `path`, in its `S-1-...` form.
#[expect(unsafe_code, reason = "the owner is read by Win32 calls")]
fn owner_sid(path: &Path) -> Result<String, DataDirError> {
    let wide_path = wide::wide(path.as_os_str());
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: The path is NUL-terminated; `owner` points into `descriptor`, which the call
    // allocates and this function frees.
    let status = unsafe {
        GetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != 0 {
        return Err(DataDirError::Win(WinError::from_code(
            "GetNamedSecurityInfoW",
            status,
        )));
    }
    let sid = sid_string(owner);
    // SAFETY: The descriptor was allocated by GetNamedSecurityInfoW and `owner`, which points
    // into it, isn't used after this.
    unsafe { LocalFree(descriptor) };
    sid
}

/// The SID of the owner of the open `file`, in its `S-1-...` form.
#[expect(unsafe_code, reason = "the owner is read by Win32 calls")]
fn handle_owner_sid(file: &File) -> Result<String, DataDirError> {
    use std::os::windows::io::AsRawHandle as _;

    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: The handle is the open file, which may read its owner; `owner` points into
    // `descriptor`, which the call allocates and this function frees.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != 0 {
        return Err(DataDirError::Win(WinError::from_code(
            "GetSecurityInfo",
            status,
        )));
    }
    let sid = sid_string(owner);
    // SAFETY: The descriptor was allocated by GetSecurityInfo and `owner`, which points into
    // it, isn't used after this.
    unsafe { LocalFree(descriptor) };
    sid
}

/// `sid` in its `S-1-...` form.
#[expect(unsafe_code, reason = "the SID is converted by a Win32 call")]
fn sid_string(sid: PSID) -> Result<String, DataDirError> {
    let mut text: PWSTR = ptr::null_mut();
    // SAFETY: `sid` is a valid SID and `text` receives a LocalAlloc'd string freed below.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return Err(DataDirError::Win(WinError::last("ConvertSidToStringSidW")));
    }
    // SAFETY: The conversion wrote a NUL-terminated string at `text`.
    let sid = String::from_utf16_lossy(unsafe { nul_terminated(text) });
    // SAFETY: The string was allocated by the conversion and isn't used after this.
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, c_void};
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read as _, Write as _};
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::{env, process, ptr, slice, thread};

    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetTokenInformation, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
        GetFileInformationByHandleEx,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::PROTECTED_FILE_SDDL;
    use crate::data_dir_error::DataDirError;
    use crate::descriptor::Descriptor;
    use crate::elevation::Elevation;
    use crate::file_access::FileAccess;
    use crate::found::Found;
    use crate::win_error::WinError;
    use crate::{database_file, log_file, wide};

    /// The volume and the file on it that a handle refers to, which no other file shares while
    /// this one exists.
    #[derive(Debug, PartialEq, Eq)]
    struct FileId {
        volume: u64,
        file: [u8; 16],
    }

    impl FileId {
        #[expect(unsafe_code, reason = "GetFileInformationByHandleEx is a Win32 call")]
        fn of(file: &File) -> Result<Self, WinError> {
            let mut info = FILE_ID_INFO::default();
            let size = u32::try_from(size_of::<FILE_ID_INFO>()).expect("a small structure");
            // SAFETY: The handle is the open file and the buffer is a FILE_ID_INFO of `size`
            // bytes.
            let read = unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileIdInfo,
                    (&raw mut info).cast(),
                    size,
                )
            };
            if read == 0 {
                return Err(WinError::last("GetFileInformationByHandleEx"));
            }
            Ok(Self {
                volume: info.VolumeSerialNumber,
                file: info.FileId.Identifier,
            })
        }
    }

    /// A file in a new directory for `test`, owned by this process's user and with the
    /// protected access list `D:P(A;;FA;;;WD)`, full control for everyone, as a user could
    /// have planted it before the directory was secured.
    fn planted(test: &str) -> Planted {
        let planted = planted_with(test, "D:P(A;;FA;;;WD)");
        assert_eq!(
            dacl_sddl(&planted.file),
            "D:PAI(A;;FA;;;WD)",
            "planted as asked"
        );
        planted
    }

    /// A file in a new directory for `test`, owned by this process's user and with the
    /// protected access list `sddl`.
    fn planted_with(test: &str, sddl: &str) -> Planted {
        let dir = scratch(test);
        fs::create_dir(&dir).expect("a test directory");
        let file = dir.join("blackbox.log");
        fs::write(&file, "planted\n").expect("a planted file");
        own(&file);
        set_dacl(&file, sddl);
        Planted { dir, file }
    }

    /// Gives `path` the access list `sddl` describes, and nothing inherited.
    #[expect(unsafe_code, reason = "the access list is set by a Win32 call")]
    fn set_dacl(path: &Path, sddl: &str) {
        let descriptor = Descriptor::try_new(sddl).expect("the SDDL parses");
        let dacl = descriptor.dacl().expect("it has an access list");
        let wide_path = wide::wide(path.as_os_str());
        // SAFETY: The path is NUL-terminated and `dacl` points into `descriptor`, which
        // outlives the call.
        let status = unsafe {
            SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null(),
            )
        };
        assert_eq!(status, 0, "the owner may set the access list");
    }

    /// A planted file and the directory it is in.
    struct Planted {
        dir: PathBuf,
        file: PathBuf,
    }

    /// The access list a protected directory's file gets, in SDDL as Windows writes it once
    /// set, marked as computed by its inheritance rules.
    fn protected_file_dacl() -> String {
        let protected = Descriptor::try_new(PROTECTED_FILE_SDDL).expect("the SDDL parses");
        descriptor_sddl(protected.attributes().lpSecurityDescriptor).replacen("D:P", "D:PAI", 1)
    }

    /// Makes the user this process runs as the owner of `path`, as when a user created it,
    /// whatever owner an elevated process would give it by default.
    #[expect(
        unsafe_code,
        reason = "the token is read and the owner set by Win32 calls"
    )]
    fn own(path: &Path) {
        let mut token = ptr::null_mut();
        // SAFETY: GetCurrentProcess has no preconditions; its pseudo-handle needs no closing.
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: The process handle is valid and `token` receives a new handle.
        let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) };
        assert_ne!(opened, 0, "the process token should open");
        // SAFETY: OpenProcessToken returned a new handle that nothing else owns.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut buffer = vec![0_u64; 64];
        let mut returned = 0;
        // SAFETY: The buffer holds 512 bytes, aligned for TOKEN_USER, which is more than a
        // TOKEN_USER and its SID take.
        let read = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast::<c_void>(),
                512,
                &raw mut returned,
            )
        };
        assert_ne!(read, 0, "the token's user should be readable");
        // SAFETY: GetTokenInformation wrote a TOKEN_USER at the start of the buffer.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        let wide_path = wide::wide(path.as_os_str());
        // SAFETY: The path is NUL-terminated and the SID points into `buffer`, which outlives
        // the call; only the owner is set.
        let status = unsafe {
            SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                user.User.Sid,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
            )
        };
        assert_eq!(
            status, 0,
            "anyone may make themselves the owner of their own file"
        );
    }

    /// The access list of `path` in SDDL.
    #[expect(unsafe_code, reason = "the access list is read by a Win32 call")]
    fn dacl_sddl(path: &Path) -> String {
        let wide_path = wide::wide(path.as_os_str());
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: The path is NUL-terminated and `descriptor` receives a LocalAlloc'd
        // descriptor freed below; the other outputs aren't asked for.
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &raw mut descriptor,
            )
        };
        assert_eq!(status, 0, "the access list should be readable");
        let sddl = descriptor_sddl(descriptor);
        // SAFETY: The descriptor was allocated by GetNamedSecurityInfoW and isn't used after
        // this.
        unsafe { LocalFree(descriptor) };
        sddl
    }

    /// The access list of `descriptor` in SDDL, as Windows writes it.
    #[expect(unsafe_code, reason = "the descriptor is converted by a Win32 call")]
    fn descriptor_sddl(descriptor: PSECURITY_DESCRIPTOR) -> String {
        let mut text: *mut u16 = ptr::null_mut();
        let mut len = 0;
        // SAFETY: The descriptor is valid and `text` receives a LocalAlloc'd string of `len`
        // units, freed below.
        let converted = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &raw mut text,
                &raw mut len,
            )
        };
        assert_ne!(converted, 0, "the descriptor should convert to SDDL");
        let units = usize::try_from(len).expect("a short string");
        // SAFETY: The conversion wrote `len` units at `text`.
        let sddl = wide::from_wide(unsafe { slice::from_raw_parts(text, units) });
        // SAFETY: The string was allocated by the conversion and isn't used after this.
        unsafe { LocalFree(text.cast()) };
        sddl
    }

    /// Removes a test's directory when the test ends, failed or not.
    struct RemovedAtEnd<'dir>(&'dir Path);

    impl Drop for RemovedAtEnd<'_> {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(self.0) {
                assert!(
                    thread::panicking(),
                    "the test directory should be removable: {error}"
                );
            }
        }
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("blackbox-{test}-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        dir
    }

    #[test]
    fn the_protected_directory_is_created_owned_by_administrators_or_refused() {
        let dir = scratch("protected");
        let created = super::create_protected(&dir, super::PROTECTED_DIR_SDDL);
        match Elevation::current().expect("the token is readable") {
            Elevation::Elevated => {
                created.expect("the descriptor parses and the directory is made");
                assert_eq!(
                    super::owner_sid(&dir).expect("readable"),
                    "S-1-5-32-544",
                    "the Administrators group owns it, whatever the default owner"
                );
                super::create_protected(&dir, super::PROTECTED_DIR_SDDL)
                    .expect("an existing directory is fine");
                fs::remove_dir(&dir).expect("the test directory should be removable");
            }
            Elevation::Limited => {
                let error = created.expect_err("a user can't give a directory to administrators");
                assert!(
                    error
                        .to_string()
                        .contains("CreateDirectoryW failed with 0x51b"),
                    "refused for the owner, which the descriptor parses into: {error}"
                );
                assert!(!dir.exists(), "nothing is created");
            }
        }
    }

    #[test]
    fn an_existing_directory_gets_the_protected_access_list() {
        let dir = scratch("resecured");
        fs::create_dir(&dir).expect("a directory with the temporary directory's access");
        assert!(
            !dacl_sddl(&dir).starts_with("D:P"),
            "it starts out inheriting its parent's access"
        );
        super::apply_protected(&dir, super::PROTECTED_DIR_SDDL)
            .expect("the owner may replace the access list");
        let protected = Descriptor::try_new(super::PROTECTED_DIR_SDDL).expect("the SDDL parses");
        let expected = descriptor_sddl(protected.attributes().lpSecurityDescriptor)
            .replacen("D:P", "D:PAI", 1);
        assert!(
            expected.starts_with("D:PAI(A;OICI;FA;;;SY)") && expected.ends_with(";;;BU)"),
            "SYSTEM first, Users last: {expected}"
        );
        assert_eq!(
            dacl_sddl(&dir),
            expected,
            "only the protected list, which Windows marks as passed on to what the directory \
             holds, and nothing inherited"
        );
        fs::remove_dir(&dir).expect("the parent still lets its owner remove it");
    }

    /// [`PROTECTED_FILE_SDDL`] without its owner, which only an administrator may give a file,
    /// for the tests that run as a user.
    fn unowned_protected_sddl() -> &'static str {
        let dacl = PROTECTED_FILE_SDDL
            .find("D:")
            .expect("the protected files have an access list");
        &PROTECTED_FILE_SDDL[dacl..]
    }

    /// Opens `path` to write as a user who planted it would, sharing it with everyone, so it
    /// stays open across the service's open.
    fn hold_for_writing(path: &Path) -> File {
        use std::os::windows::fs::OpenOptionsExt as _;

        OpenOptions::new()
            .append(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)
            .expect("everyone may open it to write")
    }

    /// What `path` holds now.
    fn contents(path: &Path) -> String {
        let mut text = String::new();
        File::open(path)
            .expect("readable")
            .read_to_string(&mut text)
            .expect("text");
        text
    }

    #[test]
    fn the_access_list_is_reset_through_the_handle() {
        let Planted { dir, file } = planted("reset-dacl");
        let opened = File::open(&file).expect("everyone may open it");
        super::reset_dacl(&opened).expect("its owner may replace the access list");
        drop(opened);
        let expected = protected_file_dacl();
        assert!(
            expected.starts_with("D:PAI(A;;FA;;;SY)") && expected.ends_with(";;;BU)"),
            "SYSTEM first, Users last, nothing passed on: {expected}"
        );
        assert_eq!(
            dacl_sddl(&file),
            expected,
            "everyone's full control is gone"
        );
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_planted_file_is_untrusted_and_replaced_while_its_planter_holds_it() {
        let Planted { dir, file } = planted("planted-replaced");
        let mut planter = hold_for_writing(&file);
        let owner = super::handle_owner_sid(&planter).expect("its owner is readable");
        assert!(
            !super::is_trusted_owner(&owner),
            "a file this user owns is not trusted: {owner}"
        );
        let old = FileId::of(&planter).expect("the planted file's ID");

        let unowned = unowned_protected_sddl();
        super::replace_with_new(&file, unowned).expect("the file is replaced");

        let new = File::open(&file).expect("the new file opens");
        assert_ne!(
            FileId::of(&new).expect("the new file's ID"),
            old,
            "the path names another file"
        );
        assert_eq!(contents(&file), "", "the new file starts empty");
        assert_eq!(
            dacl_sddl(&file),
            descriptor_sddl(
                Descriptor::try_new(unowned)
                    .expect("parses")
                    .attributes()
                    .lpSecurityDescriptor
            ),
            "with only the protected access list"
        );
        writeln!(planter, "written later").expect("the planter's handle still writes");
        assert_eq!(
            FileId::of(&planter).expect("readable"),
            old,
            "to the old file"
        );
        assert_eq!(contents(&file), "", "and nothing reaches the new one");
        let names = fs::read_dir(&dir).expect("listable").count();
        assert_eq!(
            names, 1,
            "no name is left behind, the temporary one included"
        );
        drop(planter);
        drop(new);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_planted_file_its_planter_holds_without_sharing_deletion_is_left_and_refused() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let Planted { dir, file } = planted("planted-held");
        let planter = OpenOptions::new()
            .append(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&file)
            .expect("everyone may open it to write");
        let old = FileId::of(&planter).expect("the planted file's ID");
        let unowned = unowned_protected_sddl();
        let error = super::replace_with_new(&file, unowned)
            .expect_err("a file no one may delete can't lose its name");
        assert!(
            error
                .to_string()
                .contains("SetFileInformationByHandle failed with 0x20"),
            "refused as shared: {error}"
        );
        assert_eq!(
            FileId::of(&File::open(&file).expect("still there")).expect("readable"),
            old,
            "the planted file keeps its name, and the caller never opens it"
        );
        let names = fs::read_dir(&dir).expect("listable").count();
        assert_eq!(names, 1, "the new file is removed");
        drop(planter);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_planted_log_in_a_protected_directory_is_replaced_or_refused() {
        let Planted { dir, file } = planted("planted-log");
        let mut planter = hold_for_writing(&file);
        let old = FileId::of(&planter).expect("the planted file's ID");
        let opened = log_file::open_log_file(&file, FileAccess::Protected);
        match Elevation::current().expect("the token is readable") {
            Elevation::Elevated => {
                let opened = opened.expect("an administrator may replace the file");
                assert_eq!(
                    opened.found,
                    Found::Replaced,
                    "an untrusted file is not reused"
                );
                assert_ne!(
                    FileId::of(&opened.file).expect("readable"),
                    old,
                    "the log is a new file"
                );
                drop(opened);
                assert_eq!(
                    super::owner_sid(&file).expect("readable"),
                    "S-1-5-32-544",
                    "the Administrators group owns it"
                );
                assert_eq!(
                    dacl_sddl(&file),
                    descriptor_sddl(
                        Descriptor::try_new(PROTECTED_FILE_SDDL)
                            .expect("parses")
                            .attributes()
                            .lpSecurityDescriptor
                    ),
                    "and only it may change it"
                );
                writeln!(planter, "written later").expect("the planter's handle still writes");
                assert_eq!(contents(&file), "", "but not to the log");
            }
            Elevation::Limited => {
                let error = opened.expect_err("a user can't give the file to administrators");
                assert!(
                    error.to_string().contains("CreateFileW failed with 0x51b"),
                    "refused for the owner, not for access: {error}"
                );
                assert_eq!(
                    FileId::of(&File::open(&file).expect("still there")).expect("readable"),
                    old,
                    "the planted file is left as it was"
                );
            }
        }
        drop(planter);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_planted_database_journal_is_replaced_or_the_database_refused() {
        let Planted { dir, file } = planted("planted-journal");
        let journal = dir.join("blackbox.db-journal");
        fs::rename(&file, &journal).expect("planted as the database's journal");
        let prepared =
            database_file::prepare_database_file(&dir.join("blackbox.db"), FileAccess::Protected);
        match Elevation::current().expect("the token is readable") {
            Elevation::Elevated => {
                assert_eq!(
                    prepared.expect("an administrator may replace the journal"),
                    Found::Replaced,
                    "an untrusted journal is not reused"
                );
                assert_eq!(
                    contents(&journal),
                    "",
                    "an empty journal is no journal to replay"
                );
                assert_eq!(
                    super::owner_sid(&journal).expect("readable"),
                    "S-1-5-32-544",
                    "the Administrators group owns it"
                );
            }
            Elevation::Limited => {
                prepared.expect_err("a user can't give the database to administrators");
                assert_eq!(
                    contents(&journal),
                    "planted\n",
                    "the journal is left as it was"
                );
            }
        }
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    /// The access list of the file at `path`, which a test expects to be the one `sddl` gives.
    fn assert_dacl_of(path: &Path, sddl: &str) {
        assert_eq!(
            dacl_sddl(path),
            descriptor_sddl(
                Descriptor::try_new(sddl)
                    .expect("parses")
                    .attributes()
                    .lpSecurityDescriptor
            ),
            "only the protected access list"
        );
    }

    /// The names in `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("listable")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("ASCII")
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_planted_file_whose_access_list_leaves_everyone_out_is_replaced() {
        let Planted { dir, file } = planted_with("planted-shut", "D:P(A;;WD;;;OW)");
        let _removed = RemovedAtEnd(&dir);
        let denied = File::open(&file).expect_err("no one may read it, its owner included");
        assert_eq!(
            denied.raw_os_error(),
            i32::try_from(ERROR_ACCESS_DENIED).ok(),
            "refused for access: {denied}"
        );
        assert!(
            !super::is_trusted_link_owner(&file).expect("a refused owner read is an answer"),
            "a file whose owner can't be read is not trusted"
        );

        let unowned = unowned_protected_sddl();
        let found = super::secure_in_place(&file, unowned).expect("the file is replaced");

        assert_eq!(found, Found::Replaced, "an unreadable file is not reused");
        assert_eq!(contents(&file), "", "the new file starts empty");
        assert_dacl_of(&file, unowned);
        assert_eq!(
            names_in(&dir),
            ["blackbox.log"],
            "the planted file is gone and no temporary name is left"
        );
    }

    #[test]
    fn a_junction_at_the_name_is_replaced_and_its_target_left_alone() {
        let dir = scratch("planted-junction");
        let _removed = RemovedAtEnd(&dir);
        let elsewhere = dir.join("elsewhere");
        fs::create_dir_all(&elsewhere).expect("a test directory");
        fs::write(elsewhere.join("kept.txt"), "kept\n").expect("a file in the target");
        let file = dir.join("blackbox.log");
        let made = Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(&file)
            .arg(&elsewhere)
            .output()
            .expect("cmd runs");
        assert!(
            made.status.success(),
            "a user may make a junction: {made:?}"
        );
        assert!(
            fs::symlink_metadata(&file)
                .expect("readable")
                .file_type()
                .is_symlink(),
            "a junction is at the name"
        );

        let unowned = unowned_protected_sddl();
        let found = super::secure_in_place(&file, unowned).expect("the junction is replaced");

        assert_eq!(found, Found::Replaced, "a link is never kept");
        let metadata = fs::symlink_metadata(&file).expect("readable");
        assert!(
            metadata.is_file() && metadata.len() == 0,
            "a new empty file is at the name"
        );
        assert_dacl_of(&file, unowned);
        assert_eq!(
            names_in(&elsewhere),
            ["kept.txt"],
            "what the junction pointed to is untouched"
        );
        assert_eq!(
            names_in(&dir),
            ["blackbox.log", "elsewhere"],
            "no temporary name is left"
        );
    }

    #[test]
    fn a_directory_at_the_name_is_refused_and_left_alone() {
        let dir = scratch("planted-dir");
        let _removed = RemovedAtEnd(&dir);
        let file = dir.join("blackbox.log");
        fs::create_dir_all(&file).expect("a directory at the file's name");
        fs::write(file.join("inside.txt"), "inside\n").expect("a file in it");

        let error = super::secure_in_place(&file, unowned_protected_sddl())
            .expect_err("nothing can be renamed over a directory");

        assert!(
            matches!(&error, DataDirError::NotAFile { path } if *path == file),
            "refused as a directory: {error}"
        );
        assert_eq!(
            names_in(&file),
            ["inside.txt"],
            "the directory is left as it was"
        );
        assert_eq!(
            names_in(&dir),
            ["blackbox.log"],
            "nothing is created beside it"
        );
    }

    #[test]
    fn leftover_temporary_files_of_exactly_that_form_are_removed() {
        let dir = scratch("stale-temporaries");
        let _removed = RemovedAtEnd(&dir);
        fs::create_dir(&dir).expect("a test directory");
        let file = dir.join("blackbox.log");
        let stale = "blackbox.log.0123456789abcdef.new";
        let kept = [
            "blackbox.log.0123456789ABCDEF.new",
            "blackbox.log.0123456789abcde.new",
            "blackbox.log.0123456789abcdef0.new",
            "blackbox.log.0123456789abcdef.old",
            "blackbox.logx0123456789abcdef.new",
            "ring.bin.0123456789abcdef.new",
        ];
        for name in kept.iter().chain([&stale]) {
            fs::write(dir.join(name), "").expect("a file");
        }

        super::secure_in_place(&file, unowned_protected_sddl()).expect("a missing file is created");

        let mut expected: Vec<&str> = kept.to_vec();
        expected.push("blackbox.log");
        expected.sort_unstable();
        assert_eq!(names_in(&dir), expected, "only {stale} is removed");
    }

    #[test]
    fn a_temporary_name_is_the_file_name_a_dot_sixteen_lowercase_hex_digits_and_new() {
        let name = OsStr::new("ring.bin");
        assert!(super::is_temporary_for(
            OsStr::new("ring.bin.00ff00ff00ff00ff.new"),
            name
        ));
        for other in [
            "ring.bin",
            "ring.bin.new",
            "ring.bin..new",
            "ring.bin.00ff00ff00ff00fg.new",
            "ring.bin.00FF00FF00FF00FF.new",
            "ring.bin00ff00ff00ff00ff.new",
            "ring.bin.00ff00ff00ff00ff.new.new",
            "Ring.bin.00ff00ff00ff00ff.new",
            "xring.bin.00ff00ff00ff00ff.new",
        ] {
            assert!(!super::is_temporary_for(OsStr::new(other), name), "{other}");
        }
    }

    #[test]
    fn only_system_trusted_installer_and_administrators_are_trusted_owners() {
        for sid in [
            "S-1-5-18",
            "S-1-5-32-544",
            "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
        ] {
            assert!(super::is_trusted_owner(sid), "{sid}");
        }
        for sid in [
            "S-1-5-32-545",
            "S-1-1-0",
            "S-1-5-21-1-2-3-1001",
            "S-1-5-18-1",
            "",
        ] {
            assert!(!super::is_trusted_owner(sid), "{sid}");
        }
    }

    #[test]
    fn a_protected_directory_is_refused_under_a_user_owned_one() {
        let parent = scratch("user-parent");
        fs::create_dir(&parent).expect("a directory");
        own(&parent);
        let dir = parent.join("blackbox");
        assert!(
            matches!(
                super::prepare_protected_dir(&dir),
                Err(DataDirError::UntrustedParent { path }) if path == parent
            ),
            "the user who owns the directory above could swap this one out"
        );
        assert!(!dir.exists(), "nothing is created there");
        fs::remove_dir(&parent).expect("the test directory should be removable");
    }

    #[test]
    fn the_folders_windows_keeps_its_programs_and_data_in_are_trusted_parents() {
        for dir in [super::program_files_dir(), super::program_data_dir()] {
            let dir = dir.expect("Windows knows the folder");
            let parent = dir.parent().expect("a folder above");
            let owner = super::owner_sid(parent).expect("anyone may read its owner");
            assert!(
                super::is_trusted_owner(&owner),
                "{} is owned by {owner}",
                parent.display()
            );
        }
    }

    #[test]
    #[expect(unsafe_code, reason = "the test changes this process's environment")]
    fn the_service_folders_ignore_the_environment() {
        let decoy = env::temp_dir().join("blackbox-decoy");
        for name in ["ProgramFiles", "ProgramData"] {
            // SAFETY: nextest runs each test in a process of its own, and on Windows std guards
            // its own environment reads with the lock `set_var` takes.
            unsafe { env::set_var(name, &decoy) };
        }
        for dir in [super::program_files_dir(), super::program_data_dir()] {
            let dir = dir.expect("Windows knows the folder");
            assert!(
                !dir.starts_with(&decoy),
                "{} follows a variable a user can set",
                dir.display()
            );
            assert!(
                dir.ends_with("blackbox") && dir.is_absolute(),
                "{}",
                dir.display()
            );
        }
    }
}
