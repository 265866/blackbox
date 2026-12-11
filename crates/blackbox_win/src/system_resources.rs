use std::path::Path;
use std::{env, fs, mem, ptr};

use blackbox_core::doctor::{self, MEMORY_MANAGEMENT_KEY, PagingFile};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::{registry, wide};

/// The installed memory Windows can use, in bytes.
#[expect(unsafe_code, reason = "GlobalMemoryStatusEx is a Win32 call")]
#[must_use]
pub fn installed_memory() -> Option<u64> {
    // SAFETY: An all-zero MEMORYSTATUSEX is a valid value of the plain struct.
    let mut status: MEMORYSTATUSEX = unsafe { mem::zeroed() };
    status.dwLength = u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?;
    // SAFETY: The struct is the size its length says, as the call needs.
    (unsafe { GlobalMemoryStatusEx(&raw mut status) } != 0).then_some(status.ullTotalPhys)
}

/// The kernel's paged and nonpaged pools now, in bytes, from `GetPerformanceInfo`'s
/// `KernelTotal`.
#[expect(unsafe_code, reason = "GetPerformanceInfo is a Win32 call")]
#[must_use]
pub fn kernel_pool_bytes() -> Option<u64> {
    // SAFETY: An all-zero PERFORMANCE_INFORMATION is a valid value of the plain struct.
    let mut info: PERFORMANCE_INFORMATION = unsafe { mem::zeroed() };
    let size = u32::try_from(size_of::<PERFORMANCE_INFORMATION>()).ok()?;
    // SAFETY: The struct is `size` bytes, as the call is told.
    if unsafe { GetPerformanceInfo(&raw mut info, size) } == 0 {
        return None;
    }
    let pages = u64::try_from(info.KernelTotal).ok()?;
    let page = u64::try_from(info.PageSize).ok()?;
    pages.checked_mul(page)
}

/// The boot volume's drive, such as `C:`, from `SystemDrive`, or `C:` when that isn't set.
#[must_use]
pub fn system_drive() -> String {
    env::var("SystemDrive")
        .ok()
        .map(|drive| doctor::drive_of(&drive))
        .filter(|drive| !drive.is_empty())
        .unwrap_or_else(|| "C:".to_owned())
}

/// The page files Windows uses now, with their sizes and how each is sized. A page file's size
/// is read from its directory entry, since Windows holds it open without sharing.
#[must_use]
pub fn paging_files() -> Vec<PagingFile> {
    let existing = registry::strings(MEMORY_MANAGEMENT_KEY, "ExistingPageFiles");
    let settings = registry::strings(MEMORY_MANAGEMENT_KEY, "PagingFiles");
    PagingFile::from_registry(&existing, &settings, |path| {
        fs::metadata(path).ok().map(|metadata| metadata.len())
    })
}

/// The bytes free to this account on the volume of `path`, which needn't exist itself: the
/// nearest folder above it that does is asked.
#[expect(unsafe_code, reason = "GetDiskFreeSpaceExW is a Win32 call")]
#[must_use]
pub fn free_bytes(path: &Path) -> Option<u64> {
    let folder = path.ancestors().find(|folder| folder.is_dir())?;
    let name = wide::wide(folder.as_os_str());
    let mut free = 0_u64;
    // SAFETY: The name is NUL-terminated; the totals not wanted are left null.
    let read = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &raw mut free,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (read != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use std::env;

    #[test]
    fn this_machine_has_memory_a_kernel_and_free_space() {
        let memory = super::installed_memory().expect("memory");
        let kernel = super::kernel_pool_bytes().expect("kernel pools");
        assert!(kernel > 0 && kernel < memory, "{kernel} of {memory}");
        assert!(
            super::free_bytes(&env::temp_dir().join("missing").join("file")).is_some(),
            "free space above a missing file"
        );
        assert_eq!(super::system_drive().len(), 2, "a drive such as C:");
    }
}
