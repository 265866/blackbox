use std::fmt::{self, Display, Formatter};

use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::guid::Guid;
use crate::decode::guid_name;
use crate::decode::json::{Json, JsonObject};

/// The size of a CPER record header, UEFI Appendix N.2.1.
pub(crate) const HEADER_LEN: usize = 128;

/// A CPER record's header, UEFI Appendix N.2.1, `WHEA_ERROR_RECORD_HEADER` in `cper.h`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CperHeader {
    /// `Revision`, such as `0x0210`.
    pub revision: u16,
    /// `SectionCount`.
    pub section_count: u16,
    /// `ErrorSeverity`.
    pub severity: CperSeverity,
    /// `ValidationBits`: which of `PlatformID`, `TimeStamp` and `PartitionID` hold values.
    pub validation_bits: u32,
    /// `RecordLength`, the header, the descriptors and the sections together.
    pub record_length: u32,
    /// `TimeStamp`, when its validation bit is set.
    pub timestamp: Option<CperTimestamp>,
    /// `PlatformID`, when its validation bit is set.
    pub platform_id: Option<Guid>,
    /// `PartitionID`, when its validation bit is set.
    pub partition_id: Option<Guid>,
    /// `CreatorID`: who wrote the record.
    pub creator_id: Guid,
    /// `NotificationType`: how the error reached the operating system.
    pub notification_type: Guid,
    /// `RecordID`.
    pub record_id: u64,
    /// `Flags`: recovered, previous error, simulated and Windows' own flags.
    pub flags: u32,
    /// `PersistenceInfo`.
    pub persistence_info: u64,
}

/// A CPER `ErrorSeverity` or `SectionSeverity`, `WHEA_ERROR_SEVERITY` in `cper.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CperSeverity {
    /// 0, `WheaErrSevRecoverable`.
    Recoverable,
    /// 1, `WheaErrSevFatal`.
    Fatal,
    /// 2, `WheaErrSevCorrected`.
    Corrected,
    /// 3, `WheaErrSevInformational`.
    Informational,
    /// A value the specification doesn't define, kept as it is.
    Other(u32),
}

/// A CPER `TimeStamp`, UEFI Appendix N.2.1: binary calendar fields, which Windows writes in
/// UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CperTimestamp {
    /// The year, century included.
    pub year: u16,
    /// The month, 1 to 12.
    pub month: u8,
    /// The day of the month.
    pub day: u8,
    /// The hour.
    pub hours: u8,
    /// The minute.
    pub minutes: u8,
    /// The second.
    pub seconds: u8,
    /// Whether the time is precise, bit 0 of the flags byte.
    pub precise: bool,
}

impl CperHeader {
    /// The header at the start of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` holds fewer than 128 bytes or the signatures are wrong.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, HEADER_LEN, "header")?;
        let signature: [u8; 4] = layout.array(0)?;
        if &signature != b"CPER" {
            return Err(CperError::Signature { found: signature });
        }
        let signature_end = layout.u32(6)?;
        if signature_end != 0xffff_ffff {
            return Err(CperError::SignatureEnd {
                found: signature_end,
            });
        }
        let validation_bits = layout.u32(16)?;
        let valid = |bit: u32| validation_bits >> bit & 1 == 1;
        let stamp: [u8; 8] = layout.array(24)?;
        Ok(Self {
            revision: layout.u16(4)?,
            section_count: layout.u16(10)?,
            severity: CperSeverity::from_raw(layout.u32(12)?),
            validation_bits,
            record_length: layout.u32(20)?,
            timestamp: valid(1).then(|| CperTimestamp::from_bytes(stamp)),
            platform_id: if valid(0) {
                Some(layout.guid(32)?)
            } else {
                None
            },
            partition_id: if valid(2) {
                Some(layout.guid(48)?)
            } else {
                None
            },
            creator_id: layout.guid(64)?,
            notification_type: layout.guid(80)?,
            record_id: layout.u64(96)?,
            flags: layout.u32(104)?,
            persistence_info: layout.u64(108)?,
        })
    }

    /// The header as JSON. `PlatformID` and `PartitionID` are left out, since they can
    /// identify the machine.
    #[must_use]
    pub fn to_json(&self) -> Json {
        JsonObject::new()
            .with("Revision", Json::hex(u64::from(self.revision)))
            .with("SectionCount", Json::number(u64::from(self.section_count)))
            .with("ErrorSeverity", Json::text(&self.severity.to_string()))
            .with("ValidationBits", Json::hex(u64::from(self.validation_bits)))
            .with("RecordLength", Json::number(u64::from(self.record_length)))
            .with(
                "TimeStamp",
                Json::optional(self.timestamp, |stamp| Json::text(&stamp.to_string())),
            )
            .with("CreatorID", guid_json(&self.creator_id, guid_name::creator))
            .with(
                "NotificationType",
                guid_json(&self.notification_type, guid_name::notify_type),
            )
            .with("RecordID", Json::hex(self.record_id))
            .with("Flags", Json::hex(u64::from(self.flags)))
            .with("PersistenceInfo", Json::hex(self.persistence_info))
            .build()
    }
}

/// `guid` as JSON, with the name `name_of` finds for it.
pub(crate) fn guid_json(guid: &Guid, name_of: fn(&Guid) -> Option<&'static str>) -> Json {
    JsonObject::new()
        .with("guid", Json::text(&guid.to_string()))
        .with("name", Json::optional(name_of(guid), Json::text))
        .build()
}

impl CperSeverity {
    /// The severity `value` stands for.
    #[must_use]
    pub fn from_raw(value: u32) -> Self {
        match value {
            0 => Self::Recoverable,
            1 => Self::Fatal,
            2 => Self::Corrected,
            3 => Self::Informational,
            other => Self::Other(other),
        }
    }
}

impl Display for CperSeverity {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recoverable => f.write_str("Recoverable"),
            Self::Fatal => f.write_str("Fatal"),
            Self::Corrected => f.write_str("Corrected"),
            Self::Informational => f.write_str("Informational"),
            Self::Other(value) => write!(f, "severity {value}"),
        }
    }
}

impl CperTimestamp {
    /// The timestamp in its 8 bytes: seconds, minutes, hours, flags, day, month, year and
    /// century.
    fn from_bytes(bytes: [u8; 8]) -> Self {
        let [seconds, minutes, hours, flags, day, month, year, century] = bytes;
        Self {
            year: u16::from(century) * 100 + u16::from(year),
            month,
            day,
            hours,
            minutes,
            seconds,
            precise: flags & 1 == 1,
        }
    }
}

impl Display for CperTimestamp {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hours, self.minutes, self.seconds
        )
    }
}
