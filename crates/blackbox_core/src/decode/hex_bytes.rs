/// The bytes the hexadecimal digits in `text` spell, or `None` for an odd count or another
/// character.
pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for index in (0..text.len()).step_by(2) {
        bytes.push(u8::from_str_radix(text.get(index..index + 2)?, 16).ok()?);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn whole_bytes_of_hex_digits_only() {
        assert_eq!(
            super::from_hex("0aFF"),
            Some(vec![0x0a, 0xff]),
            "mixed case"
        );
        assert_eq!(super::from_hex(""), Some(Vec::new()), "empty");
        assert_eq!(super::from_hex("abc"), None, "odd length");
        assert_eq!(super::from_hex("zz"), None, "not hex");
        assert_eq!(super::from_hex("+1"), None, "a sign isn't a digit");
        assert_eq!(super::from_hex("é0"), None, "not ASCII");
    }
}
