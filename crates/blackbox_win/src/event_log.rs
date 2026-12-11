use std::{iter, ptr};

use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::EventLog::{
    DeregisterEventSource, EVENTLOG_ERROR_TYPE, RegisterEventSourceW, ReportEventW,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegSetValueExW,
};

use crate::service::SERVICE_NAME;
use crate::wide;
use crate::win_error::WinError;

/// The event source's key under `HKEY_LOCAL_MACHINE`.
const SOURCE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\EventLog\Application\blackbox";

/// The message file the events render with. Every Windows has it, and its message 3299 is
/// `%1 %2 %3 %4 %5 %6 %7 %8 %9.`, which shows the text given as `%1` with the other eight
/// left empty.
const MESSAGE_FILE: &str = r"%SystemRoot%\System32\netmsg.dll";

/// The id of the message in [`MESSAGE_FILE`] that shows its insertion strings.
const GENERIC_MESSAGE: u32 = 3299;

/// The insertion strings [`GENERIC_MESSAGE`] takes.
const INSERTIONS: usize = 9;

/// `EVENTLOG_ERROR_TYPE`, `EVENTLOG_WARNING_TYPE` and `EVENTLOG_INFORMATION_TYPE`, the types the
/// source supports.
const TYPES_SUPPORTED: u32 = 7;

/// Writes `message` to the Windows Application log as an error from the `blackbox` source, for
/// a failure the service can't put in its own log, such as one before its log file is open.
///
/// # Errors
///
/// Returns the error of `RegisterEventSourceW` or `ReportEventW`.
#[expect(unsafe_code, reason = "the event log is written by Win32 calls")]
pub fn report_to_event_log(message: &str) -> Result<(), WinError> {
    let source = wide::wide(SERVICE_NAME.as_ref());
    // SAFETY: A null server is the local machine, and the source name is NUL-terminated.
    let log = unsafe { RegisterEventSourceW(ptr::null(), source.as_ptr()) };
    if log.is_null() {
        return Err(WinError::last("RegisterEventSourceW"));
    }
    let strings = insertion_strings(message);
    let pointers: Vec<*const u16> = strings.iter().map(Vec::as_ptr).collect();
    let count = u16::try_from(pointers.len()).unwrap_or(u16::MAX);
    // SAFETY: `log` is the open source, and `pointers` holds `count` NUL-terminated strings
    // that `strings` keeps alive across the call; no user SID and no raw data are passed.
    let reported = unsafe {
        ReportEventW(
            log,
            EVENTLOG_ERROR_TYPE,
            0,
            GENERIC_MESSAGE,
            ptr::null_mut(),
            count,
            0,
            pointers.as_ptr(),
            ptr::null(),
        )
    };
    let error = WinError::last("ReportEventW");
    // SAFETY: `log` came from RegisterEventSourceW and isn't used after this.
    unsafe { DeregisterEventSource(log) };
    if reported == 0 {
        return Err(error);
    }
    Ok(())
}

/// The insertion strings for [`GENERIC_MESSAGE`]: `message`, then empty strings for the rest.
fn insertion_strings(message: &str) -> Vec<Vec<u16>> {
    iter::once(wide::wide(message.as_ref()))
        .chain(iter::repeat_with(|| vec![0]).take(INSERTIONS - 1))
        .collect()
}

/// Registers the `blackbox` event source in the Application log, so its events render with
/// their text. Needs an elevated process.
///
/// # Errors
///
/// Returns the error of creating the key or setting its values, such as access denied when
/// not elevated.
#[expect(unsafe_code, reason = "the registry is written by Win32 calls")]
pub fn register_event_source() -> Result<(), WinError> {
    let subkey = wide::wide(SOURCE_KEY.as_ref());
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: The subkey is NUL-terminated, a null class and security attributes are allowed,
    // `key` receives the opened key, and a null disposition isn't asked for.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            ptr::null(),
            &raw mut key,
            ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(WinError::from_code("RegCreateKeyExW", status));
    }
    let message_file: Vec<u8> = wide::wide(MESSAGE_FILE.as_ref())
        .iter()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let result = set_value(key, "EventMessageFile", REG_EXPAND_SZ, &message_file).and_then(|()| {
        set_value(
            key,
            "TypesSupported",
            REG_DWORD,
            &TYPES_SUPPORTED.to_le_bytes(),
        )
    });
    // SAFETY: The key was opened above and isn't used after this.
    unsafe { RegCloseKey(key) };
    result
}

/// Sets the value `name` of the open `key` to `data` of type `kind`.
#[expect(unsafe_code, reason = "RegSetValueExW is a Win32 call")]
fn set_value(key: HKEY, name: &str, kind: u32, data: &[u8]) -> Result<(), WinError> {
    let name = wide::wide(name.as_ref());
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    // SAFETY: The key is open for setting values, the name is NUL-terminated, and `data` is
    // `len` bytes.
    let status = unsafe { RegSetValueExW(key, name.as_ptr(), 0, kind, data.as_ptr(), len) };
    if status != 0 {
        return Err(WinError::from_code("RegSetValueExW", status));
    }
    Ok(())
}

/// Removes the `blackbox` event source, if it is registered. Needs an elevated process.
///
/// # Errors
///
/// Returns the error of deleting the key, such as access denied when not elevated.
#[expect(unsafe_code, reason = "RegDeleteKeyW is a Win32 call")]
pub fn unregister_event_source() -> Result<(), WinError> {
    let subkey = wide::wide(SOURCE_KEY.as_ref());
    // SAFETY: The subkey is NUL-terminated.
    let status = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, subkey.as_ptr()) };
    if status != 0 && status != ERROR_FILE_NOT_FOUND {
        return Err(WinError::from_code("RegDeleteKeyW", status));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_message_fills_the_first_of_nine_insertions() {
        let strings = super::insertion_strings("the ring is a link");
        assert_eq!(strings.len(), 9, "the generic message takes nine");
        assert_eq!(
            String::from_utf16_lossy(&strings[0]),
            "the ring is a link\0",
            "the message, NUL-terminated"
        );
        assert!(
            strings[1..].iter().all(|text| text == &[0]),
            "the rest are empty"
        );
    }
}
