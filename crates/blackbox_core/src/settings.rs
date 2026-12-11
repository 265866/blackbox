/// The recorder's settings, from `blackbox.conf` in the data directory.
///
/// The file is optional and holds `key = value` lines; a blank line or one that starts with `#`
/// is skipped. The only key is `pawnio`, `on` or `off`. Anything else is an error, never a
/// guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settings {
    /// Whether the recorder may use the `PawnIO` driver.
    pub pawnio: PawnioSetting,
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
    /// Returns an error for a line that isn't `key = value`, a key other than `pawnio`, a value
    /// other than `on` or `off`, or a key given twice.
    pub fn parse(text: &str) -> Result<Self, SettingsError> {
        let mut settings = Self::default();
        let mut seen = false;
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
            if key != "pawnio" {
                return Err(fail(format!(
                    "unknown setting {key:?}; the only one is `pawnio`"
                )));
            }
            if seen {
                return Err(fail("`pawnio` is set twice".to_owned()));
            }
            seen = true;
            settings.pawnio = match value {
                "on" => PawnioSetting::On,
                "off" => PawnioSetting::Off,
                _ => return Err(fail(format!("`pawnio` is `on` or `off`, not {value:?}"))),
            };
        }
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::{PawnioSetting, Settings};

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
            "blackbox.conf line 3: unknown setting \"smbus\"; the only one is `pawnio`",
            "the error names the line"
        );
    }
}
