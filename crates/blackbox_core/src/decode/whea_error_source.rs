use std::fmt::{self, Display, Formatter};

/// The kind of error source that reported a WHEA error, the `ErrorSource` field of WHEA-Logger
/// events: a `WHEA_ERROR_SOURCE_TYPE` from the Windows SDK's `wheadef.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WheaErrorSource(u32);

impl WheaErrorSource {
    /// The source `value` stands for.
    #[must_use]
    pub fn new(value: u32) -> Self {
        Self(value)
    }

    /// The `WHEA_ERROR_SOURCE_TYPE` value.
    #[must_use]
    pub fn raw(self) -> u32 {
        self.0
    }

    /// The description `wheadef.h` gives the value in its comment, which is the text Windows
    /// shows as "Error Source", such as `Corrected Machine Check`. `wheadef.h` repeats the
    /// comment of `0x11` on `0x12`, so `0x12` goes by its enumerator's name.
    #[must_use]
    pub fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            0x00 => "Machine Check Exception",
            0x01 => "Corrected Machine Check",
            0x02 => "Corrected Platform Error",
            0x03 => "Non-Maskable Interrupt",
            0x04 => "PCI Express Error",
            0x05 => "Other types of error sources",
            0x06 => "IA64 INIT Error Source",
            0x07 => "BOOT Error Source",
            0x08 => "SCI-based generic error source",
            0x09 => "Itanium Machine Check Abort",
            0x0a => "Itanium Machine check",
            0x0b => "Itanium Corrected Platform Error",
            0x0c => "Other types of error sources v2",
            0x0d => "SCI-based GHESv2",
            0x0e => "BMC error info",
            0x0f => "ARS PMEM Error Source",
            0x10 => "Device Driver Error Source",
            0x11 => "Arm Sync External Abort",
            0x12 => "WheaErrSrcTypeSei",
            _ => return None,
        })
    }
}

impl Display for WheaErrorSource {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "error source {}", self.0),
        }
    }
}
