use std::marker::PhantomData;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, WaitForSingleObject,
};

use crate::descriptor::Descriptor;
use crate::wide;
use crate::win_error::WinError;

/// The mutex monitoring programs take around PCI configuration access, such as an AMD SMN read
/// through the root complex's index and data registers, so two programs don't interleave the
/// index write of one with the data read of another. `LibreHardwareMonitor's` `Mutexes.cs`
/// names it, and takes it for its own SMN reads.
const PCI: &str = r"Global\Access_PCI";

/// SYSTEM (S-1-5-18) and Administrators (S-1-5-32-544) get every right; everyone (S-1-1-0) may wait
/// on it and release it, as any monitoring program, elevated or not, must be able to.
/// `LibreHardwareMonitor` gives everyone every right instead.
const SDDL: &str = "D:(A;;GA;;;S-1-5-18)(A;;GA;;;S-1-5-32-544)(A;;0x00100001;;;S-1-1-0)";

/// The shared hardware bus mutex.
#[derive(Debug)]
pub(crate) struct BusMutex {
    mutex: OwnedHandle,
}

/// A hardware bus mutex held by this thread, released when dropped.
#[derive(Debug)]
pub(crate) struct BusGuard<'mutex> {
    mutex: &'mutex BusMutex,
    /// A mutex is released by the thread that took it, so the guard stays on that thread.
    on_this_thread: PhantomData<*const ()>,
}

impl BusMutex {
    pub(crate) fn pci() -> Result<Self, WinError> {
        Self::open(PCI)
    }

    /// The ISA mutex shared by Super I/O readers, as required by PawnIO.Modules' `LpcIO.p`.
    pub(crate) fn isa() -> Result<Self, WinError> {
        Self::open(r"Global\Access_ISABUS.HTP.Method")
    }

    /// Creates the mutex, or opens it when another program created it first.
    ///
    /// # Errors
    ///
    /// Returns the error of `OpenMutexW` when it can be neither created nor opened.
    #[expect(unsafe_code, reason = "CreateMutexW and OpenMutexW are Win32 calls")]
    fn open(name: &str) -> Result<Self, WinError> {
        use std::os::windows::io::FromRawHandle as _;

        let name = wide::wide(name.as_ref());
        let created = Descriptor::try_new(SDDL).ok().and_then(|descriptor| {
            let attributes = descriptor.attributes();
            // SAFETY: The attributes and the descriptor they point to live through the call,
            // and the name is NUL-terminated.
            let handle = unsafe { CreateMutexW(&raw const attributes, 0, name.as_ptr()) };
            (!handle.is_null()).then_some(handle)
        });
        let handle = if let Some(handle) = created {
            handle
        } else {
            // SAFETY: The name is NUL-terminated.
            let handle = unsafe { OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, name.as_ptr()) };
            if handle.is_null() {
                return Err(WinError::last("OpenMutexW"));
            }
            handle
        };
        // SAFETY: The handle is new and nothing else owns it.
        let mutex = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Self { mutex })
    }

    /// Takes the mutex, waiting up to `timeout`, or `None` when another program holds it that
    /// long. A mutex its last holder abandoned by exiting is taken too.
    #[expect(unsafe_code, reason = "WaitForSingleObject is a Win32 call")]
    pub(crate) fn take(&self, timeout: Duration) -> Option<BusGuard<'_>> {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: The handle is a mutex this value owns.
        let waited = unsafe { WaitForSingleObject(self.mutex.as_raw_handle(), millis) };
        (waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED).then(|| BusGuard {
            mutex: self,
            on_this_thread: PhantomData,
        })
    }
}

impl Drop for BusGuard<'_> {
    #[expect(unsafe_code, reason = "ReleaseMutex is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: This thread took the mutex in `take`: the guard isn't `Send`, so it is
        // dropped on the thread that took it.
        if unsafe { ReleaseMutex(self.mutex.mutex.as_raw_handle()) } == 0 {
            tracing::warn!(error = %WinError::last("ReleaseMutex"), "the bus mutex couldn't be released");
        }
    }
}
