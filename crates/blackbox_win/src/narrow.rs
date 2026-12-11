use std::ffi::c_char;

/// The text of a fixed-size C string, up to its first NUL or its end, with any bytes that
/// aren't UTF-8 replaced.
pub(crate) fn from_narrow(characters: &[c_char]) -> String {
    let bytes: Vec<u8> = characters
        .iter()
        .take_while(|&&character| character != 0)
        .map(|&character| character.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}
