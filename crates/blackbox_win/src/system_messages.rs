use std::ptr;

use blackbox_core::decode::WindowsMessages;
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::Diagnostics::Debug::{
    FORMAT_MESSAGE_FROM_HMODULE, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW,
};
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LOAD_LIBRARY_SEARCH_SYSTEM32,
    LoadLibraryExW,
};

use crate::message_file_error::MessageFileError;
use crate::opaque_handle::OpaqueHandle;
use crate::wide;
use crate::win_error::WinError;

/// The longest message read, in UTF-16 units. `FormatMessageW` takes at most 64 KiB.
const MESSAGE_UNITS: usize = 32 * 1024;

/// The message tables of `ntoskrnl.exe`, which names every bug check, and `ntdll.dll`, which
/// holds the text of every NTSTATUS code, loaded from System32 as data files.
///
/// The kernel's own table names the codes of the Windows that is running, new ones included,
/// so no table of names ships with this program. In `ntoskrnl.exe` the message ID of a bug
/// check is its code, and in `ntdll.dll` the ID of an NTSTATUS message is the status.
#[derive(Debug)]
pub struct SystemMessages {
    kernel: OpaqueHandle,
    ntdll: OpaqueHandle,
}

impl SystemMessages {
    /// Loads both files' resources.
    ///
    /// # Errors
    ///
    /// Returns the file that `LoadLibraryExW` couldn't load, with its error.
    pub fn open() -> Result<Self, MessageFileError> {
        let kernel = load_data_file("ntoskrnl.exe")?;
        let ntdll = match load_data_file("ntdll.dll") {
            Ok(ntdll) => ntdll,
            Err(error) => {
                free(kernel);
                return Err(error);
            }
        };
        Ok(Self { kernel, ntdll })
    }
}

impl WindowsMessages for SystemMessages {
    fn bug_check_name(&self, code: u32) -> Option<String> {
        let text = message(self.kernel, code)?;
        let name = text.split_whitespace().next()?;
        name.bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            .then(|| name.to_owned())
    }

    fn ntstatus_text(&self, status: u32) -> Option<String> {
        message(self.ntdll, status)
    }
}

impl Drop for SystemMessages {
    fn drop(&mut self) {
        free(self.kernel);
        free(self.ntdll);
    }
}

/// Loads `name` from System32 for its resources only: mapped as data, with no code run and
/// nothing resolved.
#[expect(unsafe_code, reason = "LoadLibraryExW is a Win32 call")]
fn load_data_file(name: &'static str) -> Result<OpaqueHandle, MessageFileError> {
    let file = wide::wide(name.as_ref());
    // SAFETY: The name is NUL-terminated, the file handle must be null, and the flags map the
    // file as a resource-only data file found in System32 alone.
    let module = unsafe {
        LoadLibraryExW(
            file.as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE
                | LOAD_LIBRARY_AS_IMAGE_RESOURCE
                | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(MessageFileError {
            file: name,
            source: WinError::last("LoadLibraryExW"),
        });
    }
    Ok(OpaqueHandle::new(module))
}

/// Frees a module [`load_data_file`] loaded.
#[expect(unsafe_code, reason = "FreeLibrary is a Win32 call")]
fn free(module: OpaqueHandle) {
    // SAFETY: The module came from LoadLibraryExW and nothing uses it after this.
    unsafe { FreeLibrary(module.get()) };
}

/// The message `id` in `module`'s message table, in the user's language, with its lines
/// joined by spaces and its inserts left as written, or `None` when the table has no such
/// message.
#[expect(unsafe_code, reason = "FormatMessageW is a Win32 call")]
fn message(module: OpaqueHandle, id: u32) -> Option<String> {
    let mut buffer = vec![0_u16; MESSAGE_UNITS];
    let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    // SAFETY: The module is loaded as a data file, which FORMAT_MESSAGE_FROM_HMODULE reads;
    // IGNORE_INSERTS means no arguments are read, so a null argument list is allowed; and the
    // buffer holds `size` UTF-16 units.
    let written = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_HMODULE | FORMAT_MESSAGE_IGNORE_INSERTS,
            module.get(),
            id,
            0,
            buffer.as_mut_ptr(),
            size,
            ptr::null(),
        )
    };
    let len = usize::try_from(written).ok().filter(|&len| len > 0)?;
    let text = String::from_utf16_lossy(buffer.get(..len)?);
    let joined: Vec<&str> = text.split_whitespace().collect();
    (!joined.is_empty()).then(|| joined.join(" "))
}

#[cfg(test)]
mod tests {
    use blackbox_core::decode::WindowsMessages as _;

    use super::SystemMessages;

    #[test]
    fn the_kernel_names_bug_checks_by_their_code() {
        let messages = SystemMessages::open().expect("System32 has ntoskrnl.exe and ntdll.dll");
        assert_eq!(
            messages.bug_check_name(0x1a).as_deref(),
            Some("MEMORY_MANAGEMENT"),
            "0x1A"
        );
        assert_eq!(
            messages.bug_check_name(0x124).as_deref(),
            Some("WHEA_UNCORRECTABLE_ERROR"),
            "0x124"
        );
        assert_eq!(messages.bug_check_name(0x9999), None, "no such bug check");
    }

    #[test]
    fn ntdll_has_the_text_of_ntstatus_codes() {
        let messages = SystemMessages::open().expect("System32 has ntoskrnl.exe and ntdll.dll");
        let text = messages
            .ntstatus_text(0xc000_0005)
            .expect("STATUS_ACCESS_VIOLATION has text");
        assert!(text.contains('%'), "inserts stay as written: {text}");
        assert_eq!(messages.ntstatus_text(0xc0ff_fff0), None, "no such status");
    }

    #[test]
    fn a_file_that_wont_load_is_named_in_the_error() {
        let error = super::load_data_file("blackbox-no-such-file.dll")
            .expect_err("System32 has no such file");
        assert_eq!(error.file, "blackbox-no-such-file.dll", "the file");
        assert!(
            error.to_string().starts_with(
                "blackbox-no-such-file.dll's message table can't be read (LoadLibraryExW failed"
            ),
            "{error}"
        );
    }
}
