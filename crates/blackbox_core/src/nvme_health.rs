use crate::channel::Prominence;
use crate::unit::Unit;

/// The size of the `NVMe` SMART / Health Information log page (log identifier 02h).
pub const NVME_HEALTH_LOG_LEN: usize = 512;

/// The `NVMe` SMART / Health Information log page, as the `NVMe` base specification lays it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvmeHealth {
    /// Critical warning bits: spare below threshold, temperature, reliability, read-only,
    /// volatile backup failed, persistent memory read-only.
    pub critical_warning: u8,
    /// The composite temperature in kelvins, or 0 when the drive doesn't report one.
    pub composite_kelvin: u16,
    /// The spare capacity left, in percent.
    pub available_spare: u8,
    /// The estimated share of the drive's rated life used, in percent. It can pass 100.
    pub percentage_used: u8,
    /// Power cycles.
    pub power_cycles: u128,
    /// Power-on hours.
    pub power_on_hours: u128,
    /// Times power was lost without a shutdown notification.
    pub unsafe_shutdowns: u128,
    /// Unrecovered data integrity errors.
    pub media_errors: u128,
    /// Entries in the error information log over the drive's life.
    pub error_log_entries: u128,
    /// Minutes spent above the warning composite temperature.
    pub warning_temperature_minutes: u32,
    /// Minutes spent above the critical composite temperature.
    pub critical_temperature_minutes: u32,
    /// Temperature sensors 1 to 8 in kelvins, 0 where the drive has none.
    pub sensor_kelvin: [u16; 8],
}

/// One value of an [`NvmeHealth`] as a channel: the end of its key, its unit and its value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NvmeHealthValue {
    /// The part of the key after the drive, such as `temperature`.
    pub name: &'static str,
    /// The value's unit.
    pub unit: Unit,
    /// Whether `blackbox tail` shows it by default.
    pub prominence: Prominence,
    /// The value.
    pub value: f64,
}

const SENSOR_NAMES: [&str; 8] = [
    "sensor1", "sensor2", "sensor3", "sensor4", "sensor5", "sensor6", "sensor7", "sensor8",
];

impl NvmeHealth {
    /// The log page in `log`, which holds at least its 512 bytes.
    ///
    /// # Errors
    ///
    /// Returns the length when `log` is shorter than the page.
    pub fn parse(log: &[u8]) -> Result<Self, ShortNvmeLog> {
        let page: &[u8; NVME_HEALTH_LOG_LEN] = log
            .get(..NVME_HEALTH_LOG_LEN)
            .and_then(|page| page.try_into().ok())
            .ok_or(ShortNvmeLog { len: log.len() })?;
        let u16_at = |offset: usize| u16::from_le_bytes([page[offset], page[offset + 1]]);
        let u32_at = |offset: usize| {
            u32::from_le_bytes([
                page[offset],
                page[offset + 1],
                page[offset + 2],
                page[offset + 3],
            ])
        };
        let u128_at = |offset: usize| {
            let mut bytes = [0; 16];
            bytes.copy_from_slice(&page[offset..offset + 16]);
            u128::from_le_bytes(bytes)
        };
        let mut sensor_kelvin = [0; 8];
        for (index, sensor) in sensor_kelvin.iter_mut().enumerate() {
            *sensor = u16_at(200 + 2 * index);
        }
        Ok(Self {
            critical_warning: page[0],
            composite_kelvin: u16_at(1),
            available_spare: page[3],
            percentage_used: page[5],
            power_cycles: u128_at(112),
            power_on_hours: u128_at(128),
            unsafe_shutdowns: u128_at(144),
            media_errors: u128_at(160),
            error_log_entries: u128_at(176),
            warning_temperature_minutes: u32_at(192),
            critical_temperature_minutes: u32_at(196),
            sensor_kelvin,
        })
    }

    /// Every value as a channel, in a fixed order. Temperatures the drive doesn't report are
    /// left out, so the list for one drive stays the same from read to read.
    #[must_use]
    pub fn values(&self) -> Vec<NvmeHealthValue> {
        let value = |name, unit, prominence, value| NvmeHealthValue {
            name,
            unit,
            prominence,
            value,
        };
        let mut values = Vec::with_capacity(18);
        if let Some(celsius) = celsius(self.composite_kelvin) {
            values.push(value(
                "temperature",
                Unit::Celsius,
                Prominence::Summary,
                celsius,
            ));
        }
        for (name, &kelvin) in SENSOR_NAMES.iter().zip(&self.sensor_kelvin) {
            if let Some(celsius) = celsius(kelvin) {
                values.push(value(name, Unit::Celsius, Prominence::Detail, celsius));
            }
        }
        let detail = |name, unit, number: f64| value(name, unit, Prominence::Detail, number);
        values.extend([
            detail(
                "critical_warning",
                Unit::Flags,
                f64::from(self.critical_warning),
            ),
            detail(
                "available_spare",
                Unit::Percent,
                f64::from(self.available_spare),
            ),
            detail(
                "percentage_used",
                Unit::Percent,
                f64::from(self.percentage_used),
            ),
            detail(
                "warning_temperature_minutes",
                Unit::Count,
                f64::from(self.warning_temperature_minutes),
            ),
            detail(
                "critical_temperature_minutes",
                Unit::Count,
                f64::from(self.critical_temperature_minutes),
            ),
            detail("power_cycles", Unit::Count, counter(self.power_cycles)),
            detail("power_on_hours", Unit::Count, counter(self.power_on_hours)),
            detail(
                "unsafe_shutdowns",
                Unit::Count,
                counter(self.unsafe_shutdowns),
            ),
            detail("media_errors", Unit::Count, counter(self.media_errors)),
            detail(
                "error_log_entries",
                Unit::Count,
                counter(self.error_log_entries),
            ),
        ]);
        values
    }
}

/// A log page buffer shorter than 512 bytes.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the NVMe health log holds {len} bytes, fewer than 512")]
pub struct ShortNvmeLog {
    len: usize,
}

/// `kelvin` in degrees Celsius, or `None` for 0, which means no sensor. `NVMe` reports whole
/// kelvins, and drive tools subtract 273.
fn celsius(kelvin: u16) -> Option<f64> {
    (kelvin != 0).then(|| f64::from(kelvin) - 273.0)
}

/// A 128-bit counter as a float, exact below 2^53.
#[expect(
    clippy::cast_precision_loss,
    reason = "a drive's counters stay far below 2^53, where a float is exact"
)]
fn counter(value: u128) -> f64 {
    value as f64
}

#[cfg(test)]
mod tests {
    use super::{NVME_HEALTH_LOG_LEN, NvmeHealth};
    use crate::unit::Unit;

    /// A made-up log page with a value in every field the parser reads.
    fn log() -> Vec<u8> {
        let mut log = vec![0; NVME_HEALTH_LOG_LEN];
        log[0] = 0x02;
        log[1..3].copy_from_slice(&313_u16.to_le_bytes());
        log[3] = 100;
        log[5] = 7;
        log[112..128].copy_from_slice(&1_234_u128.to_le_bytes());
        log[128..144].copy_from_slice(&5_678_u128.to_le_bytes());
        log[144..160].copy_from_slice(&42_u128.to_le_bytes());
        log[160..176].copy_from_slice(&1_u128.to_le_bytes());
        log[176..192].copy_from_slice(&3_u128.to_le_bytes());
        log[192..196].copy_from_slice(&11_u32.to_le_bytes());
        log[196..200].copy_from_slice(&2_u32.to_le_bytes());
        log[200..202].copy_from_slice(&320_u16.to_le_bytes());
        log[202..204].copy_from_slice(&305_u16.to_le_bytes());
        log
    }

    #[test]
    fn every_field_comes_from_its_spec_offset() {
        let health = NvmeHealth::parse(&log()).expect("512 bytes");
        assert_eq!(health.critical_warning, 0x02, "critical warning");
        assert_eq!(health.composite_kelvin, 313, "composite temperature");
        assert_eq!(health.available_spare, 100, "spare");
        assert_eq!(health.percentage_used, 7, "used");
        assert_eq!(health.power_cycles, 1_234, "power cycles");
        assert_eq!(health.power_on_hours, 5_678, "hours");
        assert_eq!(health.unsafe_shutdowns, 42, "unsafe shutdowns");
        assert_eq!(health.media_errors, 1, "media errors");
        assert_eq!(health.error_log_entries, 3, "error log entries");
        assert_eq!(health.warning_temperature_minutes, 11, "warning minutes");
        assert_eq!(health.critical_temperature_minutes, 2, "critical minutes");
        assert_eq!(
            health.sensor_kelvin,
            [320, 305, 0, 0, 0, 0, 0, 0],
            "sensors"
        );
    }

    #[test]
    fn values_skip_missing_sensors_and_convert_kelvin() {
        let values = NvmeHealth::parse(&log()).expect("512 bytes").values();
        let names: Vec<&str> = values.iter().map(|value| value.name).collect();
        assert_eq!(
            names[..4],
            ["temperature", "sensor1", "sensor2", "critical_warning"],
            "sensors 3 to 8 report 0 and are left out"
        );
        assert_eq!(values[0].value, 40.0, "313 K");
        assert_eq!(values[0].unit, Unit::Celsius, "Celsius");
        let unsafe_shutdowns = values
            .iter()
            .find(|value| value.name == "unsafe_shutdowns")
            .expect("always present");
        assert_eq!(unsafe_shutdowns.value, 42.0, "the counter");
    }

    #[test]
    fn a_short_buffer_is_an_error() {
        assert_eq!(
            NvmeHealth::parse(&[0; 100]).map_err(|error| error.to_string()),
            Err("the NVMe health log holds 100 bytes, fewer than 512".to_owned()),
            "100 bytes"
        );
    }
}
