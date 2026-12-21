use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};

use crate::wide;
use crate::win_error::WinError;

/// The longest key name the registry allows, in UTF-16 units, with its NUL.
const MAX_KEY_NAME: usize = 256;

/// The bytes of `HKEY_LOCAL_MACHINE\{key}\{value}`, of a type `flags` allows. A `REG_EXPAND_SZ`
/// value read as `RRF_RT_REG_SZ` comes back with its environment variables expanded.
#[expect(unsafe_code, reason = "RegGetValueW is a Win32 call")]
fn value_bytes(key: &str, value: &str, flags: u32) -> Option<Vec<u8>> {
    let key = wide::wide(key.as_ref());
    let value = wide::wide(value.as_ref());
    let mut size = 0_u32;
    // SAFETY: Both names are NUL-terminated; a null buffer asks only for the size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut size,
        )
    };
    if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
        return None;
    }
    let mut buffer = vec![0_u8; usize::try_from(size).ok()?];
    // SAFETY: The buffer holds `size` bytes, the size the first call asked for.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    buffer.truncate(usize::try_from(size).ok()?);
    Some(buffer)
}

fn units(bytes: &[u8]) -> Vec<u16> {
    let (units, _) = bytes.as_chunks::<2>();
    units.iter().map(|unit| u16::from_le_bytes(*unit)).collect()
}

/// The string `HKEY_LOCAL_MACHINE\{key}\{value}`, trimmed, with environment variables expanded,
/// or `None` when it is missing or empty.
pub(crate) fn string(key: &str, value: &str) -> Option<String> {
    let bytes = value_bytes(key, value, RRF_RT_REG_SZ)?;
    let text = wide::from_wide(&units(&bytes));
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The `DWORD` `HKEY_LOCAL_MACHINE\{key}\{value}`.
pub(crate) fn dword(key: &str, value: &str) -> Option<u32> {
    let bytes = value_bytes(key, value, RRF_RT_REG_DWORD)?;
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

/// The binary value `HKEY_LOCAL_MACHINE\{key}\{value}`.
pub(crate) fn binary(key: &str, value: &str) -> Option<Vec<u8>> {
    value_bytes(key, value, RRF_RT_REG_BINARY)
}

/// The strings of the `REG_MULTI_SZ` `HKEY_LOCAL_MACHINE\{key}\{value}`, without empty ones.
pub(crate) fn strings(key: &str, value: &str) -> Vec<String> {
    let Some(bytes) = value_bytes(key, value, RRF_RT_REG_MULTI_SZ) else {
        return Vec::new();
    };
    units(&bytes)
        .split(|&unit| unit == 0)
        .map(String::from_utf16_lossy)
        .filter(|text| !text.trim().is_empty())
        .collect()
}

/// An open registry key, closed when dropped.
#[derive(Debug)]
struct OpenKey(HKEY);

impl OpenKey {
    /// `HKEY_LOCAL_MACHINE\{key}` opened to read, or `None` when it is missing or denied.
    #[expect(unsafe_code, reason = "RegOpenKeyExW is a Win32 call")]
    fn open(key: &str) -> Option<Self> {
        let name = wide::wide(key.as_ref());
        let mut handle: HKEY = ptr::null_mut();
        // SAFETY: The name is NUL-terminated and `handle` receives a key that `Drop` closes.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                name.as_ptr(),
                0,
                KEY_READ,
                &raw mut handle,
            )
        };
        (status == ERROR_SUCCESS).then_some(Self(handle))
    }
}

impl Drop for OpenKey {
    #[expect(unsafe_code, reason = "RegCloseKey is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: The key was opened by `open` and nothing uses it after this.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Whether `HKEY_LOCAL_MACHINE\{key}` exists and can be read.
pub(crate) fn key_exists(key: &str) -> bool {
    OpenKey::open(key).is_some()
}

/// The names of the subkeys of `HKEY_LOCAL_MACHINE\{key}`.
#[expect(unsafe_code, reason = "RegEnumKeyExW is a Win32 call")]
pub(crate) fn subkeys(key: &str) -> Vec<String> {
    let Some(open) = OpenKey::open(key) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for index in 0.. {
        let mut buffer = [0_u16; MAX_KEY_NAME];
        let mut len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: The key is open, the buffer holds `len` units, and the class and time
        // outputs are optional and left null.
        let status = unsafe {
            RegEnumKeyExW(
                open.0,
                index,
                buffer.as_mut_ptr(),
                &raw mut len,
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let len = usize::try_from(len).unwrap_or(0).min(buffer.len());
        names.push(String::from_utf16_lossy(&buffer[..len]));
    }
    names
}

/// Sets the `DWORD` `HKEY_LOCAL_MACHINE\{key}\{value}` to `data`, creating the value.
///
/// # Errors
///
/// Returns the error of `RegSetKeyValueW`, such as access denied without elevation.
#[expect(unsafe_code, reason = "RegSetKeyValueW is a Win32 call")]
pub(crate) fn set_dword(key: &str, value: &str, data: u32) -> Result<(), WinError> {
    let key = wide::wide(key.as_ref());
    let value = wide::wide(value.as_ref());
    let bytes = data.to_le_bytes();
    // SAFETY: Both names are NUL-terminated and the data is the 4 bytes of a DWORD.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            REG_DWORD,
            bytes.as_ptr().cast(),
            4,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(WinError::from_code("RegSetKeyValueW", status))
    }
}

/// Sets the `REG_SZ` `HKEY_LOCAL_MACHINE\{key}\{value}` to `data`, creating the value.
///
/// # Errors
///
/// Returns the error of `RegSetKeyValueW`, such as access denied without elevation, and
/// `ERROR_INVALID_PARAMETER` for text too long for a registry value.
#[expect(unsafe_code, reason = "RegSetKeyValueW is a Win32 call")]
pub(crate) fn set_string(key: &str, value: &str, data: &str) -> Result<(), WinError> {
    let key = wide::wide(key.as_ref());
    let value = wide::wide(value.as_ref());
    let text = wide::wide(data.as_ref());
    let Ok(bytes) = u32::try_from(text.len() * 2) else {
        return Err(WinError::from_code(
            "RegSetKeyValueW",
            ERROR_INVALID_PARAMETER,
        ));
    };
    // SAFETY: Both names are NUL-terminated, and the data is `bytes` bytes of UTF-16 text with
    // its NUL, as REG_SZ takes it.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            text.as_ptr().cast(),
            bytes,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(WinError::from_code("RegSetKeyValueW", status))
    }
}

/// Removes the value `HKEY_LOCAL_MACHINE\{key}\{value}`; one already missing is no error.
///
/// # Errors
///
/// Returns the error of `RegDeleteKeyValueW`, such as access denied without elevation.
#[expect(unsafe_code, reason = "RegDeleteKeyValueW is a Win32 call")]
pub(crate) fn delete_value(key: &str, value: &str) -> Result<(), WinError> {
    let key = wide::wide(key.as_ref());
    let value = wide::wide(value.as_ref());
    // SAFETY: Both names are NUL-terminated.
    let status = unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(WinError::from_code("RegDeleteKeyValueW", status))
    }
}
