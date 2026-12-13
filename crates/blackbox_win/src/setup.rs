use std::fs::File;
use std::os::windows::io::{FromRawHandle as _, OwnedHandle};
use std::path::{Path, PathBuf};
use std::{io, ptr};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, GetLastError, WAIT_FAILED, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, SYNCHRONIZE,
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Threading::{OpenMutexW, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::{PCWSTR, w};

use crate::data_dir_error::DataDirError;
use crate::win_error::WinError;
use crate::{data_dir, registry, wide};

const INSTALLER: &str = r"Software\265866\blackbox\Installer";
const MUTEX: PCWSTR = w!("41971e80-bf5d-4f65-9603-994cdd0e03bd.Setup");

/// An installer held open without write or delete sharing from the hash check through launch.
#[derive(Debug)]
pub struct Setup<'path> {
    path: &'path Path,
    file: File,
    _parents: Vec<File>,
}

impl<'path> Setup<'path> {
    /// Opens the exact file the caller will verify.
    ///
    /// # Errors
    ///
    /// Returns the open error, including a sharing violation if another writer has it open.
    pub fn open(path: &'path Path) -> io::Result<Self> {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        use std::path::Component;

        if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
            return Err(io::Error::other(
                "setup requires an absolute path without ..",
            ));
        }
        let open = |part: &Path, flags| -> io::Result<File> {
            let file = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | flags)
                .open(part)?;
            if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::Error::other(format!(
                    "refusing a link in the setup path: {}",
                    part.display()
                )));
            }
            Ok(file)
        };
        let mut parents = Vec::new();
        let mut prefix = PathBuf::new();
        for component in path
            .parent()
            .ok_or_else(|| io::Error::other("missing setup directory"))?
            .components()
        {
            prefix.push(component);
            if matches!(component, Component::Normal(_)) {
                parents.push(open(&prefix, FILE_FLAG_BACKUP_SEMANTICS)?);
            }
        }
        let file = open(path, 0)?;
        Ok(Self {
            path,
            file,
            _parents: parents,
        })
    }

    /// The installer's ownership record for the current service.
    #[must_use]
    pub fn recorder_owner() -> Option<u32> {
        registry::dword(INSTALLER, "Recorder")
    }

    /// A later manual service installation must not inherit setup's old ownership.
    ///
    /// # Errors
    ///
    /// Returns a registry error if the ownership record cannot be removed.
    pub fn forget_recorder() -> Result<(), WinError> {
        registry::delete_value(INSTALLER, "Recorder")
    }

    /// Inno Setup holds the unowned `SetupMutex` in release/installer.iss until it exits.
    #[must_use]
    #[expect(
        unsafe_code,
        reason = "OpenMutexW reads the installer session's named object"
    )]
    pub fn running() -> bool {
        // SAFETY: MUTEX is a static NUL-terminated string. No handle is inherited.
        let mutex = unsafe { OpenMutexW(SYNCHRONIZE, 0, MUTEX) };
        if mutex.is_null() {
            // SAFETY: This thread just failed to open the mutex, possibly due to elevation.
            return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
        }
        // SAFETY: OpenMutexW returned a new handle. Keeping it would prolong the signal.
        drop(unsafe { OwnedHandle::from_raw_handle(mutex) });
        true
    }

    /// Reads the locked installer for verification.
    #[must_use]
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Asks the Windows shell to elevate and launch the verified installer.
    ///
    /// # Errors
    ///
    /// Returns the shell error, including cancellation at the elevation prompt.
    #[expect(
        unsafe_code,
        reason = "ShellExecuteExW needs COM and NUL-terminated strings"
    )]
    pub fn launch(&self, arguments: &str, directory: &Path) -> io::Result<()> {
        let path = wide::wide(self.path.as_os_str());
        let directory = wide::wide(directory.as_os_str());
        let verb = wide::wide("runas".as_ref());
        let arguments = wide::wide(arguments.as_ref());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(u32::MAX),
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
            lpVerb: verb.as_ptr(),
            lpFile: path.as_ptr(),
            lpParameters: arguments.as_ptr(),
            lpDirectory: directory.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..SHELLEXECUTEINFOW::default()
        };
        let flags = COINIT_APARTMENTTHREADED.cast_unsigned();
        // SAFETY: The reserved parameter is null and this thread balances success below.
        let status = unsafe { CoInitializeEx(ptr::null(), flags) };
        if status < 0 {
            return Err(io::Error::other(WinError::from_code(
                "CoInitializeEx",
                status.cast_unsigned(),
            )));
        }
        // SAFETY: The strings live through the synchronous shell call. All unused fields are zero.
        let result = if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
            Err(WinError::last("ShellExecuteExW"))
        } else {
            Ok(())
        };
        // SAFETY: This thread just initialized COM successfully.
        unsafe { CoUninitialize() };
        result.map_err(io::Error::other)?;
        if info.hProcess.is_null() {
            return Err(io::Error::other("Windows returned no setup process"));
        }
        // SAFETY: SEE_MASK_NOCLOSEPROCESS gives this caller ownership of the non-null handle.
        let _process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        while !Self::running() {
            // SAFETY: _process keeps the bootstrapper's handle valid while it starts Inno Setup.
            match unsafe { WaitForSingleObject(info.hProcess, 20) } {
                WAIT_TIMEOUT => {}
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => return Err(io::Error::other("setup stopped before installation")),
            }
        }
        Ok(())
    }

    /// The current user's local, non-roaming storage for update state.
    ///
    /// # Errors
    ///
    /// Returns the Windows error if the profile location is unavailable.
    pub fn directory() -> Result<PathBuf, DataDirError> {
        Ok(data_dir::known_folder(&FOLDERID_LocalAppData)?
            .join("blackbox")
            .join("updates"))
    }

    /// Creates a marker Windows removes on process termination, even after a crash.
    ///
    /// # Errors
    ///
    /// Returns the creation error, including an existing marker.
    pub fn marker(path: &Path) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt as _;

        File::options()
            .create_new(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use super::Setup;

    #[test]
    fn the_verified_file_and_its_parent_stay_in_place_until_launch() {
        let dir = env::temp_dir().join(format!("blackbox-path-lock-{}", process::id()));
        let stage = dir.join("updates");
        let path = stage.join("setup.exe");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&path, b"fixture").unwrap();
        let setup = Setup::open(&path).unwrap();
        assert!(fs::write(&path, b"changed").is_err());
        assert!(fs::rename(&stage, dir.join("moved")).is_err());
        assert!(Setup::open(&stage.join(r"..\updates\setup.exe")).is_err());
        drop(setup);
        fs::remove_file(path).unwrap();
        fs::remove_dir(stage).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
