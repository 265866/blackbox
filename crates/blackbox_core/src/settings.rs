/// The recorder's settings, from `blackbox.conf` in the data directory.
///
/// The file is optional and holds `key = value` lines; a blank line or one that starts with `#`
/// is skipped. Unknown keys, values and duplicate settings are errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settings {
    /// Whether the recorder may use the `PawnIO` driver.
    pub pawnio: PawnioSetting,
    /// Which motherboard providers to open at startup.
    pub board: BoardSetting,
}

/// How to discover motherboard sensors. `pawnio = off` always prevents driver access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BoardSetting {
    /// Use the available providers, each with its own channel names.
    #[default]
    Auto,
    /// Direct hardware monitoring only.
    Pawnio,
    /// Use only the sensor values an existing `HWiNFO` instance shares.
    Hwinfo,
    /// Open neither provider.
    Off,
}

/// Whether the recorder may use the `PawnIO` driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PawnioSetting {
    /// It reads the CPU registers through `PawnIO` when the driver is installed: the default,
    /// since installing the driver is the choice to use it.
    #[default]
    On,
    /// It never opens the driver, such as for a game whose anti-cheat objects to it being used.
    Off,
}

/// The settings file's name in the data directory.
pub const SETTINGS_FILE: &str = "blackbox.conf";

/// Why the settings file couldn't be read.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{SETTINGS_FILE} line {line}: {problem}")]
pub struct SettingsError {
    line: usize,
    problem: String,
}

impl Settings {
    /// The settings `text`, the file's contents, holds.
    ///
    /// # Errors
    ///
    /// Returns an error for a malformed line, an unknown key or value, or a key given twice.
    pub fn parse(text: &str) -> Result<Self, SettingsError> {
        let mut settings = Self::default();
        let mut seen_pawnio = false;
        let mut seen_board = false;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, line) in text.lines().enumerate() {
            let fail = |problem: String| SettingsError {
                line: index + 1,
                problem,
            };
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| fail(format!("{line:?} isn't `key = value`")))?;
            let (key, value) = (key.trim(), value.trim());
            match key {
                "pawnio" if !seen_pawnio => {
                    seen_pawnio = true;
                    settings.pawnio = match value {
                        "on" => PawnioSetting::On,
                        "off" => PawnioSetting::Off,
                        _ => return Err(fail(format!("`pawnio` is `on` or `off`, not {value:?}"))),
                    };
                }
                "board" if !seen_board => {
                    seen_board = true;
                    settings.board = match value {
                        "auto" => BoardSetting::Auto,
                        "pawnio" => BoardSetting::Pawnio,
                        "hwinfo" => BoardSetting::Hwinfo,
                        "off" => BoardSetting::Off,
                        _ => {
                            return Err(fail(format!(
                                "invalid `board` value {value:?}. Use auto, pawnio, hwinfo or off"
                            )));
                        }
                    };
                }
                "pawnio" | "board" => return Err(fail(format!("`{key}` is set twice"))),
                _ => {
                    return Err(fail(format!(
                        "unknown setting {key:?}. Use `pawnio` or `board`"
                    )));
                }
            }
        }
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::{BoardSetting, PawnioSetting, Settings};

    #[test]
    fn motherboard_and_driver_preferences_are_independent() {
        assert_eq!(Settings::default().board, BoardSetting::Auto);
        for (value, mode) in [
            ("auto", BoardSetting::Auto),
            ("hwinfo", BoardSetting::Hwinfo),
            ("pawnio", BoardSetting::Pawnio),
            ("off", BoardSetting::Off),
        ] {
            let text = format!("board = {value}\npawnio = off");
            let settings = Settings::parse(&text).expect("valid settings");
            assert_eq!(settings.board, mode);
            assert_eq!(settings.pawnio, PawnioSetting::Off);
        }
        assert!(Settings::parse("board = on").is_err());
        assert!(Settings::parse("board = off\nboard = auto").is_err());
    }

    #[test]
    fn pawnio_is_on_unless_turned_off() {
        assert_eq!(
            Settings::parse("").expect("empty").pawnio,
            PawnioSetting::On,
            "an empty file"
        );
        assert_eq!(
            Settings::parse("# no PawnIO while gaming\npawnio = off\n")
                .expect("valid")
                .pawnio,
            PawnioSetting::Off,
            "off, after a comment"
        );
        assert_eq!(
            Settings::parse("  pawnio=on  \r\n\n")
                .expect("valid")
                .pawnio,
            PawnioSetting::On,
            "spaces and a CRLF line ending"
        );
        assert_eq!(
            Settings::parse("\u{feff}pawnio = off\r\n")
                .expect("valid")
                .pawnio,
            PawnioSetting::Off,
            "a UTF-8 byte order mark, as Notepad and Windows PowerShell's UTF8 encoding write"
        );
    }

    #[test]
    fn anything_unknown_is_an_error() {
        for text in [
            "pawnio = maybe",
            "pawnio = OFF",
            "pawnio",
            "smbus = on",
            "pawnio = off\npawnio = on",
        ] {
            assert!(Settings::parse(text).is_err(), "{text:?}");
        }
        let error = Settings::parse("\n\nsmbus = on").expect_err("unknown key");
        assert_eq!(
            error.to_string(),
            "blackbox.conf line 3: unknown setting \"smbus\". Use `pawnio` or `board`",
            "the error names the line"
        );
    }
}
