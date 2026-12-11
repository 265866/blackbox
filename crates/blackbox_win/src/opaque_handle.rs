use std::ffi::c_void;
use std::ptr;

/// A handle a C API hands out as a pointer, such as a PDH query or an NVML device, kept as its
/// address so a source that holds one can move to its lane's thread.
///
/// The API owns what the handle points to and never lets this program dereference it; the
/// value only goes back to the API, which is safe to call from any thread for the handles
/// stored here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpaqueHandle(usize);

impl OpaqueHandle {
    /// Keeps `handle`, exposing its provenance so [`OpaqueHandle::get`] can rebuild it.
    pub(crate) fn new(handle: *mut c_void) -> Self {
        Self(handle.expose_provenance())
    }

    /// The handle as the API handed it out.
    pub(crate) fn get(self) -> *mut c_void {
        ptr::with_exposed_provenance_mut(self.0)
    }
}
