//! Board and cooling readings from a copy of the public `HWiNFO` shared memory interface.
//!
//! [`hwisenssm2.h`][header] defines two packed tables. A reading points to a sensor by array index,
//! but only the sensor ID, instance and reading ID identify it across table rebuilds.
//! Original English names describe those IDs. User labels and translated names never enter
//! the catalog.
//!
//! [header]: https://raw.githubusercontent.com/qdel/myrsm/bb389d86de528a6de3348d047e58fbcee78f8222/hwisenssm2.h

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::SystemTime;

use crate::channel::{Channel, Prominence};
use crate::ring::ByteCursor;
use crate::unit::Unit;

/// The source name in the catalog.
pub const SOURCE: &str = "hwinfo";

/// Bytes through the two section descriptors, before the optional polling period.
pub const HEADER_LEN: usize = 44;

/// Bounds the copy even if the publisher reserves a much larger mapping.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// The board channels discovered when the recorder opened the source.
#[derive(Debug)]
pub struct Hwinfo {
    originals: Vec<Original>,
    channels: Vec<Channel>,
}

/// Why a snapshot cannot supply readings.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HwinfoError {
    /// The signature no longer indicates an active producer.
    #[error("HWiNFO shared memory is inactive")]
    Inactive,
    /// The tables do not describe a bounded snapshot in a supported layout.
    #[error("invalid or unsupported HWiNFO shared memory layout")]
    Layout,
    /// The producer has stopped polling or supplied an invalid time.
    #[error("HWiNFO shared memory has no recent poll")]
    Stale,
    /// Two readings claim the same hardware identity.
    #[error("HWiNFO shared memory has duplicate reading IDs")]
    Duplicate,
    /// None of the channels in this recording remain available.
    #[error("HWiNFO no longer reports any of the recorded board channels")]
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ReadingId {
    sensor: u32,
    instance: u32,
    reading: u32,
}

#[derive(Debug)]
struct Original {
    id: ReadingId,
    group: Vec<u8>,
    label: Vec<u8>,
}

struct Reading<'snapshot> {
    id: ReadingId,
    group: &'snapshot [u8],
    label: &'snapshot [u8],
    key: String,
    unit: Unit,
    value: f64,
}

impl Hwinfo {
    /// How many bytes to copy from the beginning of the mapping, given its first
    /// [`HEADER_LEN`] bytes. The caller must also check that the view covers this length.
    ///
    /// # Errors
    ///
    /// Returns an error for an inactive or invalid header.
    pub fn snapshot_len(header: &[u8]) -> Result<usize, HwinfoError> {
        Ok(Layout::parse(header)?.readings.bytes.end)
    }

    /// Discovers board channels in a snapshot, in hardware ID order.
    ///
    /// # Errors
    ///
    /// Returns an error for an inactive, stale, malformed or ambiguous snapshot.
    pub fn discover(bytes: &[u8], now: SystemTime) -> Result<Self, HwinfoError> {
        let readings = readings(bytes, now)?;
        let mut originals = Vec::with_capacity(readings.len());
        let mut channels = Vec::with_capacity(readings.len());
        for (id, reading) in readings {
            originals.push(Original {
                id,
                group: reading.group.to_vec(),
                label: reading.label.to_vec(),
            });
            channels.push(Channel::new(
                &reading.key,
                reading.unit,
                SOURCE,
                Prominence::Detail,
            ));
        }
        Ok(Self {
            originals,
            channels,
        })
    }

    /// The channels in the order [`Self::sample`] fills them.
    #[must_use]
    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }

    /// Reads the original channels from a fresh snapshot. A missing channel or an ID now
    /// describing a different measurement leaves an empty slot.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid snapshot or if every channel is missing.
    pub fn sample(
        &self,
        bytes: &[u8],
        now: SystemTime,
        values: &mut [Option<f64>],
    ) -> Result<(), HwinfoError> {
        let current = readings(bytes, now)?;
        let mut any = false;
        for ((original, channel), slot) in self.originals.iter().zip(&self.channels).zip(values) {
            *slot = current
                .get(&original.id)
                .filter(|reading| {
                    reading.group == original.group
                        && reading.label == original.label
                        && reading.unit == channel.unit
                })
                .map(|reading| reading.value);
            any |= slot.is_some();
        }
        if any {
            Ok(())
        } else {
            Err(HwinfoError::Missing)
        }
    }
}

struct Layout {
    polled: i64,
    revision: u32,
    version: u32,
    sensors: Table,
    readings: Table,
}

struct Table {
    bytes: Range<usize>,
    stride: usize,
}

impl Layout {
    fn parse(header: &[u8]) -> Result<Self, HwinfoError> {
        let mut cursor = ByteCursor::new(header);
        if cursor.take(4) != Some(b"HWiS") {
            return Err(HwinfoError::Inactive);
        }
        let version = cursor.u32().ok_or(HwinfoError::Layout)?;
        let (sensor_len, reading_len) = match version {
            1 => (264, 316),
            2 => (392, 460),
            _ => return Err(HwinfoError::Layout),
        };
        let revision = cursor.u32().ok_or(HwinfoError::Layout)?;
        let polled = cursor.i64().ok_or(HwinfoError::Layout)?;
        let sensors = Table::parse(&mut cursor, sensor_len)?;
        let readings = Table::parse(&mut cursor, reading_len)?;
        let header_len = if revision == 0 {
            HEADER_LEN
        } else {
            HEADER_LEN + 4
        };
        if sensors.bytes.start < header_len || readings.bytes.start < sensors.bytes.end {
            return Err(HwinfoError::Layout);
        }
        Ok(Self {
            polled,
            revision,
            version,
            sensors,
            readings,
        })
    }

    /// Allow three polling periods, with ten seconds of slack for fast or legacy producers
    /// and a hard one-minute limit even when the advertised period is corrupt.
    fn check_time(&self, bytes: &[u8], now: SystemTime) -> Result<(), HwinfoError> {
        let period = if self.revision == 0 {
            0
        } else {
            bytes
                .get(HEADER_LEN..)
                .and_then(word)
                .ok_or(HwinfoError::Layout)?
        };
        let limit = (3 * u64::from(period)).div_ceil(1000).clamp(10, 60);
        let now = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| HwinfoError::Stale)?
            .as_secs();
        let poll = u64::try_from(self.polled).map_err(|_| HwinfoError::Stale)?;
        if poll == 0 || poll > now || now - poll > limit {
            return Err(HwinfoError::Stale);
        }
        Ok(())
    }
}

impl Table {
    fn parse(cursor: &mut ByteCursor<'_>, minimum: usize) -> Result<Self, HwinfoError> {
        let mut next = || {
            cursor
                .u32()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(HwinfoError::Layout)
        };
        let start = next()?;
        let stride = next()?;
        let count = next()?;
        let len = stride.checked_mul(count).ok_or(HwinfoError::Layout)?;
        let end = start.checked_add(len).ok_or(HwinfoError::Layout)?;
        if stride < minimum || end > MAX_BYTES {
            return Err(HwinfoError::Layout);
        }
        Ok(Self {
            bytes: start..end,
            stride,
        })
    }
}

fn readings(
    bytes: &[u8],
    now: SystemTime,
) -> Result<BTreeMap<ReadingId, Reading<'_>>, HwinfoError> {
    let layout = Layout::parse(bytes)?;
    layout.check_time(bytes, now)?;
    let sensors = bytes.get(layout.sensors.bytes).ok_or(HwinfoError::Layout)?;
    let rows = bytes
        .get(layout.readings.bytes)
        .ok_or(HwinfoError::Layout)?;
    let mut found = BTreeMap::new();
    for row in rows.chunks_exact(layout.readings.stride) {
        if let Some(reading) = reading(row, sensors, layout.sensors.stride, layout.version)
            && found.insert(reading.id, reading).is_some()
        {
            return Err(HwinfoError::Duplicate);
        }
    }
    Ok(found)
}

/// Both versions keep the original English names and current value at the same offsets.
/// Version 2 appends a UTF-8 unit, so the degree sign survives non-Western code pages.
fn reading<'snapshot>(
    row: &'snapshot [u8],
    sensors: &'snapshot [u8],
    stride: usize,
    version: u32,
) -> Option<Reading<'snapshot>> {
    let kind = word(row)?;
    let unit_text = if version == 2 && row[444] != 0 {
        text(&row[444..460])?
    } else {
        text(&row[268..284])?
    };
    let raw = f64::from_le_bytes(row[284..292].try_into().ok()?);
    let (unit, value, metric) = match (kind, unit_text) {
        (1, b"C" | b"\xb0C" | b"\xc2\xb0C") if (-100.0..=200.0).contains(&raw) => {
            (Unit::Celsius, raw, "temperature")
        }
        (1, b"F" | b"\xb0F" | b"\xc2\xb0F") if (-148.0..=392.0).contains(&raw) => {
            (Unit::Celsius, (raw - 32.0) / 1.8, "temperature")
        }
        (2, b"V") if (-24.0..=24.0).contains(&raw) => (Unit::Volts, raw, "voltage"),
        (2, b"mV") if (-24_000.0..=24_000.0).contains(&raw) => {
            (Unit::Volts, raw / 1000.0, "voltage")
        }
        (3, rpm) if rpm.eq_ignore_ascii_case(b"RPM") && (0.0..65_535.0).contains(&raw) => {
            (Unit::Rpm, raw, "rpm")
        }
        _ => return None,
    };
    let index = usize::try_from(word(&row[4..])?).ok()?;
    let sensor = sensors.chunks_exact(stride).nth(index)?;
    let group = key_part(&sensor[8..136])?;
    let label = key_part(&row[12..140])?;
    if !board_reading(&group, &label) {
        return None;
    }
    let id = ReadingId {
        sensor: word(sensor)?,
        instance: word(&sensor[4..])?,
        reading: word(&row[8..])?,
    };
    let key = format!(
        "board.hwinfo.{group:.48}.{label:.48}.{:x}.{:x}.{:x}.{metric}",
        id.sensor, id.instance, id.reading
    );
    Some(Reading {
        id,
        group: text(&sensor[8..136])?,
        label: text(&row[12..140])?,
        key,
        unit,
        value,
    })
}

/// The interface has reading types but no motherboard class. Keep independent controllers,
/// embedded controllers and cooling devices regardless of their vendor.
fn board_reading(group: &str, label: &str) -> bool {
    let graphics = ["gpu", "igpu", "dgpu", "geforce", "radeon", "graphics"];
    let other_devices = [
        "drive", "disk", "ssd", "hdd", "nvme", "battery", "dimm", "spd", "memory", "network",
        "psu", "ups",
    ];
    if group.starts_with("s_m_a_r_t")
        || (group.starts_with("smart_") && !has_word(group, &["fan", "cooler"]))
        || has_word(group, &other_devices)
        || has_word(group, &graphics)
        || has_word(label, &graphics)
    {
        return false;
    }
    let controller = ["vr", "vrm", "fan", "pump", "cooler", "ec"];
    !has_word(group, &["cpu"]) || has_word(group, &controller) || has_word(label, &controller)
}

fn has_word(name: &str, words: &[&str]) -> bool {
    name.split('_')
        .any(|word| words.contains(&word.trim_end_matches(|c: char| c.is_ascii_digit())))
}

fn word(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn text(field: &[u8]) -> Option<&[u8]> {
    let end = field.iter().position(|&byte| byte == 0)?;
    Some(field[..end].trim_ascii())
}

fn key_part(field: &[u8]) -> Option<String> {
    let name = text(field)?;
    let mut key = String::new();
    if name.starts_with(b"-") {
        key.push_str("minus_");
    }
    for &byte in name {
        if byte.is_ascii_control() {
            return None;
        }
        if byte.is_ascii_alphanumeric() {
            key.push(char::from(byte.to_ascii_lowercase()));
        } else if !key.is_empty() && !key.ends_with('_') {
            key.push('_');
        }
    }
    if key.ends_with('_') {
        key.pop();
    }
    (!key.is_empty()).then_some(key)
}

#[cfg(test)]
mod tests;
