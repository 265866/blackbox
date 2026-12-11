use std::ffi::CStr;
use std::{mem, ptr};

use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::opaque_handle::OpaqueHandle;
use crate::wide;

/// A vendor DLL loaded from System32 alone, never from the search path, so a planted copy
/// can't run inside the service. Freed when dropped.
#[derive(Debug)]
pub(crate) struct Library {
    module: OpaqueHandle,
}

impl Library {
    /// Loads `name` from System32 only.
    #[expect(unsafe_code, reason = "LoadLibraryExW is a Win32 call")]
    pub(crate) fn load_system32(name: &str) -> Option<Self> {
        let file = wide::wide(name.as_ref());
        let module =
            // SAFETY: The name is NUL-terminated, and the flag limits the search to System32.
            unsafe { LoadLibraryExW(file.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        (!module.is_null()).then(|| Self {
            module: OpaqueHandle::new(module),
        })
    }

    /// The function `name` exports, as `F`.
    ///
    /// # Safety
    ///
    /// `F` must be an `unsafe extern "C" fn` pointer type matching the C signature of `name`.
    #[expect(
        unsafe_code,
        reason = "a resolved symbol becomes a typed function pointer"
    )]
    pub(crate) unsafe fn function<F: Copy>(&self, name: &CStr) -> Option<F> {
        // SAFETY: The module is loaded and the name is a NUL-terminated C string.
        let symbol = unsafe { GetProcAddress(self.module.get(), name.as_ptr().cast()) }?;
        assert_eq!(
            size_of::<F>(),
            size_of_val(&symbol),
            "F must be a function pointer type"
        );
        // SAFETY: The caller promises `F` is the function pointer type of this symbol, and the
        // sizes match.
        Some(unsafe { mem::transmute_copy::<_, F>(&symbol) })
    }
}

impl Drop for Library {
    #[expect(unsafe_code, reason = "FreeLibrary is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: The module was loaded by `load_system32` and nothing uses it after this.
        unsafe { FreeLibrary(self.module.get()) };
    }
}
