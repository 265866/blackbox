use std::path::{Path, PathBuf};
use std::{env, fs, ptr};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT};

use crate::data_dir_error::DataDirError;
use crate::wide;
use crate::win_error::WinError;

/// The directory the service keeps its ring and log in: `%ProgramData%\blackbox`.
///
/// # Errors
///
/// Returns an error when `ProgramData` isn't set, which Windows always sets.
pub fn program_data_dir() -> Result<PathBuf, DataDirError> {
    let base = env::var_os("ProgramData").ok_or(DataDirError::NoProgramData)?;
    Ok(PathBuf::from(base).join("blackbox"))
}

/// Creates `path` readable by users but writable only by SYSTEM and administrators, or checks
/// that the directory already there is owned by one of them and isn't a link.
///
/// The service runs as SYSTEM and preallocates and writes its ring file here, so a directory a
/// user could change would let that user point the service's writes at another file.
///
/// # Errors
///
/// Returns an error when the directory can't be created, is a link, or is owned by someone
/// else.
pub fn prepare_protected_dir(path: &Path) -> Result<(), DataDirError> {
    use std::os::windows::fs::MetadataExt as _;

    create_protected(path)?;
    let metadata = fs::symlink_metadata(path).map_err(|source| DataDirError::Io {
        path: path.to_owned(),
        source,
    })?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !metadata.is_dir() {
        return Err(DataDirError::NotADirectory {
            path: path.to_owned(),
        });
    }
    if !owned_by_system_or_administrators(path)? {
        return Err(DataDirError::UntrustedOwner {
            path: path.to_owned(),
        });
    }
    Ok(())
}

/// The data directory's access: full control for SYSTEM (S-1-5-18) and Administrators
/// (S-1-5-32-544), read and execute for Users (S-1-5-32-545), inherited by everything in it, and
/// nothing inherited from `%ProgramData%`, where users may create files.
const PROTECTED_DIR_SDDL: &str =
    "D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)(A;OICI;0x1200a9;;;S-1-5-32-545)";

/// Creates `path`, with no other user able to write to it.
#[expect(
    unsafe_code,
    reason = "the directory's security descriptor is built by Win32 calls"
)]
fn create_protected(path: &Path) -> Result<(), DataDirError> {
    let sddl = wide::wide(PROTECTED_DIR_SDDL.as_ref());
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `sddl` is a NUL-terminated wide string and `descriptor` receives a LocalAlloc'd
    // descriptor this function frees.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(DataDirError::Win(WinError::last(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW",
        )));
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let wide_path = wide::wide(path.as_os_str());
    // SAFETY: The path is NUL-terminated and the attributes point at a valid descriptor.
    let created = unsafe { CreateDirectoryW(wide_path.as_ptr(), &raw const attributes) };
    let error = WinError::last("CreateDirectoryW");
    // SAFETY: The descriptor was allocated by the conversion above and isn't used after this.
    unsafe { LocalFree(descriptor) };
    if created == 0 && error.code() != ERROR_ALREADY_EXISTS {
        return Err(DataDirError::Win(error));
    }
    Ok(())
}

/// Whether SYSTEM or the Administrators group owns `path`.
#[expect(unsafe_code, reason = "the owner is read by Win32 calls")]
fn owned_by_system_or_administrators(path: &Path) -> Result<bool, DataDirError> {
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
    // SAFETY: `owner` is a valid SID inside `descriptor`.
    let system = unsafe { IsWellKnownSid(owner, WinLocalSystemSid) } != 0;
    // SAFETY: As above.
    let administrators = unsafe { IsWellKnownSid(owner, WinBuiltinAdministratorsSid) } != 0;
    // SAFETY: The descriptor was allocated by GetNamedSecurityInfoW and `owner`, which points
    // into it, isn't used after this.
    unsafe { LocalFree(descriptor) };
    Ok(system || administrators)
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    #[test]
    fn the_protected_directory_is_created_with_its_descriptor() {
        let dir = env::temp_dir().join(format!("blackbox-protected-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        super::create_protected(&dir).expect("the descriptor parses and the directory is made");
        assert!(dir.is_dir(), "the directory exists");
        super::create_protected(&dir).expect("an existing directory is fine");
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}
