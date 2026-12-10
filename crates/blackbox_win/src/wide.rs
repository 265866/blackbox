use std::ffi::OsStr;

/// `text` as a NUL-terminated UTF-16 string for a `W` function.
pub(crate) fn wide(text: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;

    text.encode_wide().chain([0]).collect()
}

/// The UTF-16 string in `units`, up to its first NUL.
pub(crate) fn from_wide(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}
