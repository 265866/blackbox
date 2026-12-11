use std::fmt::{self, Display, Formatter};

/// A keyboard driver that can bug check the machine from the keyboard, as Microsoft's "Forcing a
/// system crash from the keyboard" lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardDriver {
    /// `kbdhid`, for USB and other HID keyboards.
    Kbdhid,
    /// `i8042prt`, for PS/2 keyboards, which works in more freezes, since it runs at a higher
    /// interrupt level.
    I8042prt,
    /// `hyperkbd`, for Hyper-V's virtual keyboard.
    Hyperkbd,
}

impl KeyboardDriver {
    /// Every driver, in the order `doctor` prints them.
    pub const ALL: [Self; 3] = [Self::Kbdhid, Self::I8042prt, Self::Hyperkbd];

    /// The driver's service name, the key under `HKLM\SYSTEM\CurrentControlSet\Services`.
    #[must_use]
    pub fn service(self) -> &'static str {
        match self {
            Self::Kbdhid => "kbdhid",
            Self::I8042prt => "i8042prt",
            Self::Hyperkbd => "hyperkbd",
        }
    }

    /// The keyboards it serves, as people know them.
    #[must_use]
    pub fn keyboards(self) -> &'static str {
        match self {
            Self::Kbdhid => "USB keyboards",
            Self::I8042prt => "PS/2 keyboards",
            Self::Hyperkbd => "the Hyper-V keyboard",
        }
    }

    /// The registry key of its `CrashOnCtrlScroll` value, under `HKEY_LOCAL_MACHINE`.
    #[must_use]
    pub fn parameters_key(self) -> String {
        format!(
            r"SYSTEM\CurrentControlSet\Services\{}\Parameters",
            self.service()
        )
    }

    /// The registry key of its custom combination, under `HKEY_LOCAL_MACHINE`.
    #[must_use]
    pub fn crashdump_key(self) -> String {
        format!(
            r"SYSTEM\CurrentControlSet\Services\{}\crashdump",
            self.service()
        )
    }
}

impl Display for KeyboardDriver {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.service())
    }
}
