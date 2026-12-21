use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

use crate::doctor::keyboard_driver::KeyboardDriver;

/// The modifier bits of `Dump1Keys` and the key each names, in the order Microsoft's
/// "Forcing a system crash from the keyboard" lists them.
const MODIFIERS: [ModifierBit; 6] = [
    ModifierBit {
        bit: 0x01,
        name: "right Shift",
    },
    ModifierBit {
        bit: 0x02,
        name: "right Ctrl",
    },
    ModifierBit {
        bit: 0x04,
        name: "right Alt",
    },
    ModifierBit {
        bit: 0x10,
        name: "left Shift",
    },
    ModifierBit {
        bit: 0x20,
        name: "left Ctrl",
    },
    ModifierBit {
        bit: 0x40,
        name: "left Alt",
    },
];

/// The keyboard drivers' `keyToScanTbl`, which `Dump2Key` indexes, as Microsoft's "Forcing a
/// system crash from the keyboard" prints it. A value with its top bit set is an extended key,
/// whose scan code has the `E0` prefix: `0x9D` is `E0 1D`, the right Ctrl key.
const KEY_TO_SCAN: [u8; 134] = [
    0x00, 0x29, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x7d, 0x0e,
    0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x00, 0x3a, 0x1e,
    0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2b, 0x1c, 0x2a, 0x00, 0x2c, 0x2d,
    0x2e, 0x2f, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x73, 0x36, 0x1d, 0x00, 0x38, 0x39, 0xb8, 0x00,
    0x9d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xd2, 0xd3, 0x00, 0x00, 0xcb,
    0xc7, 0xcf, 0x00, 0xc8, 0xd0, 0xc9, 0xd1, 0x00, 0x00, 0xcd, 0x45, 0x47, 0x4b, 0x4f, 0x00, 0xb5,
    0x48, 0x4c, 0x50, 0x52, 0x37, 0x49, 0x4d, 0x51, 0x53, 0x4a, 0x4e, 0x00, 0x9c, 0x00, 0x01, 0x00,
    0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, 0x00, 0x46, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x7b, 0x79, 0x70,
];

/// The index Microsoft calls out as special: `SysRq`, whose scan code differs on an 84-key
/// keyboard, so the table holds 0 there.
const SYSREQ_INDEX: u32 = 124;

/// A key of `keyToScanTbl`: its index, which `Dump2Key` holds, and its name.
#[derive(Debug, Clone, Copy)]
struct TableKey {
    index: u32,
    name: &'static str,
}

/// One bit of `Dump1Keys`.
#[derive(Debug, Clone, Copy)]
struct ModifierBit {
    bit: u32,
    name: &'static str,
}

/// The crash key values of one keyboard driver, as read from its service key: `CrashOnCtrlScroll`
/// under `Parameters`, and `Dump1Keys` and `Dump2Key` under `crashdump`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardCrashSettings {
    /// The driver the values belong to.
    pub driver: KeyboardDriver,
    /// Whether the driver's service is installed.
    pub installed: bool,
    /// `Parameters\CrashOnCtrlScroll`.
    pub crash_on_ctrl_scroll: Option<u32>,
    /// `crashdump\Dump1Keys`, a bit map of the modifiers to hold.
    pub dump1_keys: Option<u32>,
    /// `crashdump\Dump2Key`, an index into the driver's `keyToScanTbl`.
    pub dump2_key: Option<u32>,
}

/// The key combination that bug checks the machine with `0xE2`: hold one of the modifiers and
/// press the key twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashKey {
    /// The keys that may be held, any one of them: `right Ctrl`, or both Shift keys.
    pub modifiers: Vec<&'static str>,
    /// The key pressed twice, by the name the keyboard scan code specification gives it.
    pub key: &'static str,
}

/// What a driver's crash key values configure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashKeySetting {
    /// Neither `CrashOnCtrlScroll` nor a custom combination is set.
    Off,
    /// A combination that works after the next restart, if it was set since the last one.
    On {
        /// The combination.
        key: CrashKey,
        /// Where it comes from: `CrashOnCtrlScroll` or `crashdump`.
        from: &'static str,
        /// Something that may stop it working, such as both forms being set.
        caveat: Option<String>,
    },
    /// Values that configure no working combination, with the reason.
    Broken(String),
}

/// A combination for `crashdump`, as `doctor --fix --crash-key <COMBO>` takes it, such as
/// `right-ctrl+backspace`: one or more modifiers, then the key, joined by `+`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrashCombination {
    dump1_keys: u32,
    dump2_key: u32,
    key: &'static str,
}

/// What every keyboard driver's crash key values configure together, as `doctor`'s Crash key
/// check and `status` show it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrashKeySummary {
    /// Each working combination, with the keyboards and driver it works on and where it comes
    /// from.
    pub working: Vec<String>,
    /// Each driver's values that configure nothing or may not work, with the reason.
    pub problems: Vec<String>,
}

impl CrashKey {
    /// The default combination, right Ctrl + Scroll Lock.
    #[must_use]
    pub fn default_combination() -> Self {
        Self {
            modifiers: vec!["right Ctrl"],
            key: "Scroll Lock",
        }
    }

    /// The combination `Dump1Keys` = `modifiers` and `Dump2Key` = `index` name.
    ///
    /// # Errors
    ///
    /// Returns why the values name no combination: no documented modifier bit, an undocumented
    /// one, or an index the table has no key at.
    pub fn custom(modifiers: u32, index: u32) -> Result<Self, String> {
        let known: u32 = MODIFIERS.iter().map(|modifier| modifier.bit).sum();
        if modifiers & !known != 0 {
            return Err(format!(
                "Dump1Keys {modifiers:#x} sets bits Microsoft doesn't document ({:#x})",
                modifiers & !known
            ));
        }
        let names: Vec<&'static str> = MODIFIERS
            .iter()
            .filter(|modifier| modifiers & modifier.bit != 0)
            .map(|modifier| modifier.name)
            .collect();
        if names.is_empty() {
            return Err(format!(
                "Dump1Keys {modifiers:#x} names no key to hold, so no combination starts"
            ));
        }
        let key = key_at(index).ok_or_else(|| {
            format!("Dump2Key {index:#x} is no key in the driver's scan code table")
        })?;
        Ok(Self {
            modifiers: names,
            key,
        })
    }
}

impl Display for CrashKey {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "hold {} and press {} twice",
            self.modifiers.join(" or "),
            self.key
        )
    }
}

impl KeyboardCrashSettings {
    /// What the values configure. The custom combination needs `CrashOnCtrlScroll` 0 or
    /// absent, as Microsoft says, so both together carry a caveat.
    #[must_use]
    pub fn setting(&self) -> CrashKeySetting {
        let custom = match (self.dump1_keys, self.dump2_key) {
            (None, None) => None,
            (Some(modifiers), Some(index)) => Some(CrashKey::custom(modifiers, index)),
            (Some(_), None) => Some(Err(
                "crashdump has Dump1Keys but no Dump2Key, so no combination is complete".to_owned(),
            )),
            (None, Some(_)) => Some(Err(
                "crashdump has Dump2Key but no Dump1Keys, so no combination is complete".to_owned(),
            )),
        };
        let scroll = self.crash_on_ctrl_scroll.is_some_and(|value| value != 0);
        match (custom, scroll) {
            (None, false) => CrashKeySetting::Off,
            (None, true) => CrashKeySetting::On {
                key: CrashKey::default_combination(),
                from: "CrashOnCtrlScroll",
                caveat: None,
            },
            (Some(Ok(key)), false) => CrashKeySetting::On {
                key,
                from: "crashdump",
                caveat: None,
            },
            (Some(Ok(key)), true) => CrashKeySetting::On {
                key,
                from: "crashdump",
                caveat: Some(
                    "CrashOnCtrlScroll is also set; Microsoft says a custom combination needs \
                     it 0 or absent, so which one works is undocumented"
                        .to_owned(),
                ),
            },
            (Some(Err(reason)), false) => CrashKeySetting::Broken(reason),
            (Some(Err(reason)), true) => CrashKeySetting::On {
                key: CrashKey::default_combination(),
                from: "CrashOnCtrlScroll",
                caveat: Some(reason),
            },
        }
    }
}

/// Why a `--crash-key` combination doesn't read.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CrashCombinationError {
    /// A part before the key that names no modifier.
    #[error(
        "`{0}` is no modifier; hold right-shift, right-ctrl, right-alt, left-shift, left-ctrl or \
         left-alt, such as right-ctrl+scroll-lock"
    )]
    UnknownModifier(String),
    /// A key the keyboard drivers' scan code table doesn't hold.
    #[error(
        "`{0}` is no key in the keyboard drivers' scan code table; name one such as backspace, \
         scroll-lock, f12, page-down, sysrq or a letter"
    )]
    UnknownKey(String),
    /// No modifier before the key.
    #[error(
        "`{0}` names no modifier to hold; give one or more, then the key, such as \
         right-ctrl+scroll-lock"
    )]
    NoModifier(String),
    /// Modifiers and no key after them.
    #[error("`{0}` names no key to press after the modifiers, such as {0}+scroll-lock")]
    NoKey(String),
    /// The same modifier twice.
    #[error("{0} is given twice")]
    RepeatedModifier(&'static str),
    /// A modifier key as the key pressed twice.
    #[error("{0} is a modifier, so it can't be the key pressed twice")]
    ModifierKey(&'static str),
}

impl CrashCombination {
    /// `Dump1Keys`: the bit map of the modifiers to hold.
    #[must_use]
    pub fn dump1_keys(self) -> u32 {
        self.dump1_keys
    }

    /// `Dump2Key`: the index of the key in the drivers' `keyToScanTbl`.
    #[must_use]
    pub fn dump2_key(self) -> u32 {
        self.dump2_key
    }

    /// The combination as the drivers read it, such as "hold right Ctrl and press Backspace
    /// twice".
    #[must_use]
    pub fn crash_key(self) -> CrashKey {
        CrashKey {
            modifiers: MODIFIERS
                .iter()
                .filter(|modifier| self.dump1_keys & modifier.bit != 0)
                .map(|modifier| modifier.name)
                .collect(),
            key: self.key,
        }
    }
}

impl FromStr for CrashCombination {
    type Err = CrashCombinationError;

    /// Reads modifiers joined by `+`, then the key, each name matched ignoring case, spaces,
    /// `-` and `_`. A key whose name holds a `+`, such as `keypad+`, reads too, since every part
    /// after the last modifier is the key.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = text.split('+').collect();
        let mut dump1_keys = 0;
        let mut held = Vec::new();
        for part in &parts {
            let Some(modifier) = MODIFIERS
                .iter()
                .find(|modifier| loose(modifier.name) == loose(part))
            else {
                break;
            };
            if dump1_keys & modifier.bit != 0 {
                return Err(CrashCombinationError::RepeatedModifier(modifier.name));
            }
            dump1_keys |= modifier.bit;
            held.push(modifier.name);
        }
        let rest = parts.get(held.len()..).unwrap_or_default();
        let key = rest.join("+");
        if key.is_empty() {
            return Err(match held.as_slice() {
                [] => CrashCombinationError::NoModifier(text.to_owned()),
                [_] => CrashCombinationError::NoKey(text.trim().to_owned()),
                [.., last] => CrashCombinationError::ModifierKey(last),
            });
        }
        let Some(found) = table_key(&key) else {
            return Err(match rest {
                [first, _, ..] if held.is_empty() || table_key(first).is_none() => {
                    CrashCombinationError::UnknownModifier((*first).trim().to_owned())
                }
                _ => CrashCombinationError::UnknownKey(key.trim().to_owned()),
            });
        };
        if dump1_keys == 0 {
            return Err(CrashCombinationError::NoModifier(key.trim().to_owned()));
        }
        Ok(Self {
            dump1_keys,
            dump2_key: found.index,
            key: found.name,
        })
    }
}

impl Display for CrashCombination {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let key = self.crash_key();
        write!(f, "{} + {}", key.modifiers.join(" + "), key.key)
    }
}

impl CrashKeySummary {
    /// What `keyboards` configure, driver by driver.
    #[must_use]
    pub fn of(keyboards: &[KeyboardCrashSettings]) -> Self {
        let mut summary = Self::default();
        for keyboard in keyboards {
            match keyboard.setting() {
                CrashKeySetting::Off => {}
                CrashKeySetting::On { key, from, caveat } => {
                    summary.working.push(format!(
                        "{key} on {} ({}, from {from})",
                        keyboard.driver.keyboards(),
                        keyboard.driver
                    ));
                    if let Some(caveat) = caveat {
                        summary
                            .problems
                            .push(format!("{}: {caveat}", keyboard.driver));
                    }
                }
                CrashKeySetting::Broken(reason) => {
                    summary
                        .problems
                        .push(format!("{}: {reason}", keyboard.driver));
                }
            }
        }
        summary
    }

    /// What `doctor`'s Crash key check found, such as "hold right Ctrl and press Backspace twice
    /// on USB keyboards (kbdhid, from crashdump)" or "none configured".
    #[must_use]
    pub fn found(&self) -> String {
        match (self.working.is_empty(), self.problems.is_empty()) {
            (true, true) => "none configured".to_owned(),
            (true, false) => format!("none that works: {}", self.problems.join("; ")),
            (false, true) => self.working.join("; "),
            (false, false) => format!(
                "{}; but {}",
                self.working.join("; "),
                self.problems.join("; ")
            ),
        }
    }

    /// The command that sets a crash key when none works, for `status`: the bare
    /// `--crash-key` acts only when no driver has crash key values, so values that configure
    /// nothing need a combination named.
    #[must_use]
    pub fn hint(&self) -> Option<&'static str> {
        match (self.working.is_empty(), self.problems.is_empty()) {
            (true, true) => Some("`blackbox doctor --fix --crash-key` sets one"),
            (true, false) => {
                Some("`blackbox doctor --fix --crash-key right-ctrl+scroll-lock` replaces them")
            }
            (false, _) => None,
        }
    }
}

impl Display for CrashKeySummary {
    /// The Crash key check's finding, then the hint when no combination works, on one line.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.found())?;
        if let Some(hint) = self.hint() {
            write!(f, "; {hint}")?;
        }
        Ok(())
    }
}

/// `text` lowercased without spaces, `-` and `_`, so `Scroll Lock`, `scroll-lock` and
/// `ScrollLock` match. A name of those characters alone, the `-` key, stays as it is, trimmed.
fn loose(text: &str) -> String {
    let squeezed: String = text
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect();
    if squeezed.is_empty() {
        text.trim().to_owned()
    } else {
        squeezed
    }
}

/// The key at the lowest index in `keyToScanTbl` that `name` names, matched by [`loose`] against
/// its whole name or the part before a parenthesis, such as `SysRq`.
fn table_key(name: &str) -> Option<TableKey> {
    let wanted = loose(name);
    (0..u32::try_from(KEY_TO_SCAN.len()).unwrap_or(u32::MAX)).find_map(|index| {
        let key = key_at(index)?;
        let short = key.split_once(" (").map_or(key, |(short, _)| short);
        (loose(key) == wanted || loose(short) == wanted).then_some(TableKey { index, name: key })
    })
}

/// The name of the key at `index` in `keyToScanTbl`, by its scan code.
fn key_at(index: u32) -> Option<&'static str> {
    if index == SYSREQ_INDEX {
        return Some("SysRq (Print Screen)");
    }
    let scan = *KEY_TO_SCAN.get(usize::try_from(index).ok()?)?;
    scan_code_name(scan)
}

/// The key a scan code set 1 make code names, by Microsoft's keyboard scan code specification.
/// A code with its top bit set stands for the `E0`-prefixed code of its low seven bits.
fn scan_code_name(scan: u8) -> Option<&'static str> {
    const LETTERS_Q: [&str; 10] = ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"];
    const LETTERS_A: [&str; 9] = ["A", "S", "D", "F", "G", "H", "J", "K", "L"];
    const LETTERS_Z: [&str; 7] = ["Z", "X", "C", "V", "B", "N", "M"];
    const DIGITS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
    const FUNCTION: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10"];
    let at = |names: &[&'static str], first: u8| names.get(usize::from(scan - first)).copied();
    Some(match scan {
        0x01 => "Esc",
        0x02..=0x0b => return at(&DIGITS, 0x02),
        0x0c => "-",
        0x0d => "=",
        0x0e => "Backspace",
        0x0f => "Tab",
        0x10..=0x19 => return at(&LETTERS_Q, 0x10),
        0x1a => "[",
        0x1b => "]",
        0x1c => "Enter",
        0x1d => "left Ctrl",
        0x1e..=0x26 => return at(&LETTERS_A, 0x1e),
        0x27 => ";",
        0x28 => "'",
        0x29 => "`",
        0x2a => "left Shift",
        0x2b => "\\",
        0x2c..=0x32 => return at(&LETTERS_Z, 0x2c),
        0x33 => ",",
        0x34 => ".",
        0x35 => "/",
        0x36 => "right Shift",
        0x37 => "Keypad *",
        0x38 => "left Alt",
        0x39 => "Space",
        0x3a => "Caps Lock",
        0x3b..=0x44 => return at(&FUNCTION, 0x3b),
        0x45 => "Num Lock",
        0x46 => "Scroll Lock",
        0x47 => "Keypad 7",
        0x48 => "Keypad 8",
        0x49 => "Keypad 9",
        0x4a => "Keypad -",
        0x4b => "Keypad 4",
        0x4c => "Keypad 5",
        0x4d => "Keypad 6",
        0x4e => "Keypad +",
        0x4f => "Keypad 1",
        0x50 => "Keypad 2",
        0x51 => "Keypad 3",
        0x52 => "Keypad 0",
        0x53 => "Keypad .",
        0x57 => "F11",
        0x58 => "F12",
        0x70 => "Katakana/Hiragana",
        0x73 => "Ro",
        0x79 => "Henkan",
        0x7b => "Muhenkan",
        0x7d => "Yen",
        0x9c => "Keypad Enter",
        0x9d => "right Ctrl",
        0xb5 => "Keypad /",
        0xb8 => "right Alt",
        0xc7 => "Home",
        0xc8 => "Up",
        0xc9 => "Page Up",
        0xcb => "Left",
        0xcd => "Right",
        0xcf => "End",
        0xd0 => "Down",
        0xd1 => "Page Down",
        0xd2 => "Insert",
        0xd3 => "Delete",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CrashCombination, CrashCombinationError, CrashKey, CrashKeySetting, CrashKeySummary,
        KeyboardCrashSettings,
    };
    use crate::doctor::keyboard_driver::KeyboardDriver;

    /// `Dump1Keys` and `Dump2Key` for `text`.
    fn combination(text: &str) -> Result<[u32; 2], CrashCombinationError> {
        let parsed: Result<CrashCombination, CrashCombinationError> = text.parse();
        parsed.map(|combination| [combination.dump1_keys(), combination.dump2_key()])
    }

    fn settings(scroll: Option<u32>, keys: Option<u32>, key: Option<u32>) -> KeyboardCrashSettings {
        KeyboardCrashSettings {
            driver: KeyboardDriver::Kbdhid,
            installed: true,
            crash_on_ctrl_scroll: scroll,
            dump1_keys: keys,
            dump2_key: key,
        }
    }

    #[test]
    fn right_ctrl_and_index_15_is_backspace() {
        let setting = settings(None, Some(2), Some(0x0f)).setting();
        let CrashKeySetting::On { key, from, caveat } = setting else {
            panic!("a complete custom combination: {setting:?}");
        };
        assert_eq!(key.to_string(), "hold right Ctrl and press Backspace twice");
        assert_eq!(from, "crashdump", "custom values");
        assert_eq!(caveat, None, "no CrashOnCtrlScroll beside it");
    }

    #[test]
    fn crash_on_ctrl_scroll_is_right_ctrl_and_scroll_lock() {
        let setting = settings(Some(1), None, None).setting();
        assert_eq!(
            setting,
            CrashKeySetting::On {
                key: CrashKey {
                    modifiers: vec!["right Ctrl"],
                    key: "Scroll Lock",
                },
                from: "CrashOnCtrlScroll",
                caveat: None,
            },
            "the default combination"
        );
        assert_eq!(
            CrashKey::custom(0x02, 125),
            Ok(CrashKey::default_combination()),
            "right Ctrl and the scan table's Scroll Lock"
        );
    }

    #[test]
    fn microsofts_example_0x3d_is_the_spacebar() {
        let key = CrashKey::custom(0x02, 0x3d).expect("documented values");
        assert_eq!(key.key, "Space", "Microsoft's example");
        let both_shifts = CrashKey::custom(0x11, 0x3d).expect("documented values");
        assert_eq!(
            both_shifts.modifiers,
            vec!["right Shift", "left Shift"],
            "0x11 is either Shift key"
        );
    }

    #[test]
    fn extended_keys_and_sysreq_are_named() {
        assert_eq!(CrashKey::custom(2, 64).expect("index 64").key, "right Ctrl");
        assert_eq!(CrashKey::custom(2, 75).expect("index 75").key, "Insert");
        assert_eq!(
            CrashKey::custom(2, 124).expect("index 124").key,
            "SysRq (Print Screen)"
        );
    }

    #[test]
    fn incomplete_or_undocumented_values_are_broken() {
        let cases = [
            (settings(None, Some(2), None), "no Dump2Key"),
            (settings(None, None, Some(0x0f)), "no Dump1Keys"),
            (settings(None, Some(0), Some(0x0f)), "names no key to hold"),
            (settings(None, Some(0x08), Some(0x0f)), "doesn't document"),
            (settings(None, Some(2), Some(0)), "no key in the driver's"),
            (settings(None, Some(2), Some(200)), "no key in the driver's"),
        ];
        for (settings, reason) in cases {
            match settings.setting() {
                CrashKeySetting::Broken(text) => {
                    assert!(text.contains(reason), "{settings:?}: {text}");
                }
                other => panic!("{settings:?} should be broken: {other:?}"),
            }
        }
    }

    #[test]
    fn nothing_set_is_off_and_zero_scroll_is_off() {
        assert_eq!(
            settings(None, None, None).setting(),
            CrashKeySetting::Off,
            "none"
        );
        assert_eq!(
            settings(Some(0), None, None).setting(),
            CrashKeySetting::Off,
            "zero"
        );
    }

    #[test]
    fn both_forms_carry_a_caveat() {
        let CrashKeySetting::On { caveat, .. } = settings(Some(1), Some(2), Some(0x0f)).setting()
        else {
            panic!("a combination");
        };
        assert!(
            caveat.is_some_and(|caveat| caveat.contains("0 or absent")),
            "Microsoft's rule"
        );
    }

    #[test]
    fn named_combinations_read_as_their_registry_values() {
        assert_eq!(
            combination("right-ctrl+backspace"),
            Ok([2, 0x0f]),
            "the custom combination of the machine this was built on"
        );
        assert_eq!(
            combination("right-ctrl+scroll-lock"),
            Ok([2, 125]),
            "the default combination"
        );
        assert_eq!(
            combination("left-shift+right-shift+f12"),
            Ok([0x11, 123]),
            "both Shift keys and F12"
        );
        for spelling in [
            "Right-Ctrl+ScrollLock",
            "right_ctrl+scroll_lock",
            "RIGHT CTRL + SCROLL LOCK",
        ] {
            assert_eq!(combination(spelling), Ok([2, 125]), "{spelling}");
        }
        assert_eq!(
            combination("right-ctrl+page-down"),
            Ok([2, 86]),
            "an extended key"
        );
        assert_eq!(combination("right-alt+sysrq"), Ok([4, 124]), "SysRq");
        assert_eq!(combination("right-ctrl+keypad+"), Ok([2, 106]), "Keypad +");
        assert_eq!(combination("right-ctrl+-"), Ok([2, 12]), "the - key");
        let backspace: CrashCombination = "right-ctrl+backspace".parse().expect("valid");
        assert_eq!(
            backspace.crash_key().to_string(),
            "hold right Ctrl and press Backspace twice",
            "as the Crash key check names it"
        );
    }

    #[test]
    fn every_named_index_reads_back_from_its_name() {
        for index in 0..u32::try_from(super::KEY_TO_SCAN.len()).expect("small") {
            let Some(name) = super::key_at(index) else {
                continue;
            };
            let parsed: Result<CrashCombination, CrashCombinationError> =
                format!("left-alt+{name}").parse();
            if super::MODIFIERS
                .iter()
                .any(|modifier| modifier.name == name)
            {
                assert!(
                    matches!(
                        parsed,
                        Err(CrashCombinationError::ModifierKey(_)
                            | CrashCombinationError::RepeatedModifier(_))
                    ),
                    "{name} is a modifier: {parsed:?}"
                );
                continue;
            }
            let parsed = parsed.unwrap_or_else(|error| panic!("{name} at {index}: {error}"));
            assert_eq!(parsed.dump1_keys(), 0x40, "{name}");
            assert!(
                parsed.dump2_key() <= index && super::key_at(parsed.dump2_key()) == Some(name),
                "{name} at {index} read as {}",
                parsed.dump2_key()
            );
        }
    }

    #[test]
    fn combinations_without_a_modifier_or_a_known_key_are_refused() {
        let cases = [
            ("backspace", "names no modifier"),
            ("", "names no modifier"),
            ("right-ctrl", "names no key"),
            ("super+backspace", "`super` is no modifier"),
            ("right-ctrl+super+backspace", "`super` is no modifier"),
            ("right-ctrl+hyper", "`hyper` is no key"),
            (
                "right-ctrl+right-ctrl+backspace",
                "right Ctrl is given twice",
            ),
            ("right-shift+left-ctrl", "left Ctrl is a modifier"),
            ("left-alt+leftalt", "left Alt is given twice"),
        ];
        for (text, reason) in cases {
            match combination(text) {
                Err(error) => assert!(error.to_string().contains(reason), "{text}: {error}"),
                Ok(values) => panic!("{text} should be refused: {values:?}"),
            }
        }
    }

    #[test]
    fn the_summary_names_each_driver_and_says_how_to_set_one() {
        let kbdhid = settings(None, Some(2), Some(0x0f));
        let summary = CrashKeySummary::of(&[kbdhid]);
        assert_eq!(
            summary.to_string(),
            "hold right Ctrl and press Backspace twice on USB keyboards (kbdhid, from crashdump)",
            "a working combination has no hint"
        );
        let none = CrashKeySummary::of(&[settings(None, None, None)]);
        assert_eq!(
            none.to_string(),
            "none configured; `blackbox doctor --fix --crash-key` sets one",
            "nothing set"
        );
        let broken = CrashKeySummary::of(&[settings(None, Some(2), None)]);
        assert!(
            broken
                .to_string()
                .starts_with("none that works: kbdhid: crashdump has Dump1Keys")
                && broken
                    .to_string()
                    .ends_with("--crash-key right-ctrl+scroll-lock` replaces them"),
            "{broken}"
        );
    }
}
