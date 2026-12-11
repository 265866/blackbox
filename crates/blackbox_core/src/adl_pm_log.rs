use crate::gpu_metric::{GpuMetric, GpuReadings};

/// The number of entries in ADL's `ADLPMLogDataOutput`, `ADL_PMLOG_MAX_SENSORS`.
pub const ADL_PM_LOG_SENSORS: usize = 256;

/// One `ADLSingleSensorData` from ADL's `adl_structures.h`, laid out as C lays it out so ADL
/// can write an array of them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AdlSensor {
    /// Nonzero when the GPU reports this sensor.
    pub supported: i32,
    /// The value, in the unit `adl_defines.h` gives for the sensor.
    pub value: i32,
}

/// The sensors `ADL2_New_QueryPMLogData_Get` returns for an AMD GPU, indexed by
/// `ADLSensorType`, which AMD's Overdrive 8 GPUs (Radeon VII, RX 5000 and later) answer.
#[derive(Debug, Clone, Copy)]
pub struct AdlPmLog<'log> {
    sensors: &'log [AdlSensor],
}

/// `ADLSensorType` values from `adl_defines.h`.
const CLK_GFXCLK: usize = 1;
const CLK_MEMCLK: usize = 2;
const TEMPERATURE_EDGE: usize = 8;
const TEMPERATURE_MEM: usize = 9;
const FAN_RPM: usize = 14;
const FAN_PERCENTAGE: usize = 15;
const INFO_ACTIVITY_GFX: usize = 19;
const INFO_ACTIVITY_MEM: usize = 20;
const ASIC_POWER: usize = 23;
const TEMPERATURE_HOTSPOT: usize = 27;
const TEMPERATURE_GFX: usize = 28;
const BOARD_POWER: usize = 73;

impl<'log> AdlPmLog<'log> {
    /// The log in `sensors`, entry `i` being sensor type `i`.
    #[must_use]
    pub fn new(sensors: &'log [AdlSensor]) -> Self {
        Self { sensors }
    }

    /// Every metric the log gives. Video memory in use comes from another call, so it is
    /// always `None` here.
    ///
    /// Where a GPU reports two sensors for one metric, the first listed wins: the edge
    /// temperature over the graphics block's, as `adl_defines.h` describes the edge as the die
    /// temperature, and the board's power over the chip's, since the whole board is what a
    /// power supply sees.
    #[must_use]
    pub fn readings(&self) -> GpuReadings {
        let mut readings = GpuReadings::default();
        for metric in GpuMetric::ALL {
            let sensors: &[usize] = match metric {
                GpuMetric::Temperature => &[TEMPERATURE_EDGE, TEMPERATURE_GFX],
                GpuMetric::HotspotTemperature => &[TEMPERATURE_HOTSPOT],
                GpuMetric::MemoryTemperature => &[TEMPERATURE_MEM],
                GpuMetric::Power => &[BOARD_POWER, ASIC_POWER],
                GpuMetric::GraphicsClock => &[CLK_GFXCLK],
                GpuMetric::MemoryClock => &[CLK_MEMCLK],
                GpuMetric::Utilization => &[INFO_ACTIVITY_GFX],
                GpuMetric::MemoryUtilization => &[INFO_ACTIVITY_MEM],
                GpuMetric::Fan => &[FAN_PERCENTAGE],
                GpuMetric::FanRpm => &[FAN_RPM],
                GpuMetric::MemoryUsed => &[],
            };
            let value = sensors.iter().find_map(|&sensor| self.sensor(sensor));
            readings.set(metric, value);
        }
        readings
    }

    /// ADL's video memory in use, in mebibytes, as gibibytes, or `None` when negative.
    #[must_use]
    pub fn memory_used(mebibytes: i32) -> Option<f64> {
        (mebibytes >= 0).then(|| f64::from(mebibytes) / 1024.0)
    }

    fn sensor(&self, index: usize) -> Option<f64> {
        let sensor = self.sensors.get(index)?;
        (sensor.supported != 0).then(|| f64::from(sensor.value))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ADL_PM_LOG_SENSORS, AdlPmLog, AdlSensor, BOARD_POWER, TEMPERATURE_EDGE, TEMPERATURE_GFX,
    };
    use crate::gpu_metric::GpuMetric;

    fn empty_log() -> Vec<AdlSensor> {
        vec![AdlSensor::default(); ADL_PM_LOG_SENSORS]
    }

    fn report(sensors: &mut [AdlSensor], index: usize, value: i32) {
        sensors[index] = AdlSensor {
            supported: 1,
            value,
        };
    }

    #[test]
    fn sensors_map_to_metrics_in_their_units() {
        let mut sensors = empty_log();
        report(&mut sensors, 1, 2450);
        report(&mut sensors, 2, 1250);
        report(&mut sensors, 8, 61);
        report(&mut sensors, 9, 70);
        report(&mut sensors, 14, 1450);
        report(&mut sensors, 15, 38);
        report(&mut sensors, 19, 97);
        report(&mut sensors, 20, 45);
        report(&mut sensors, 27, 84);
        report(&mut sensors, 73, 263);
        let readings = AdlPmLog::new(&sensors).readings();
        let expected = [
            (GpuMetric::GraphicsClock, Some(2450.0)),
            (GpuMetric::MemoryClock, Some(1250.0)),
            (GpuMetric::Temperature, Some(61.0)),
            (GpuMetric::MemoryTemperature, Some(70.0)),
            (GpuMetric::FanRpm, Some(1450.0)),
            (GpuMetric::Fan, Some(38.0)),
            (GpuMetric::Utilization, Some(97.0)),
            (GpuMetric::MemoryUtilization, Some(45.0)),
            (GpuMetric::HotspotTemperature, Some(84.0)),
            (GpuMetric::Power, Some(263.0)),
            (GpuMetric::MemoryUsed, None),
        ];
        for (metric, value) in expected {
            assert_eq!(readings.get(metric), value, "{metric:?}");
        }
    }

    #[test]
    fn unsupported_sensors_give_nothing_even_with_a_value() {
        let mut sensors = empty_log();
        sensors[TEMPERATURE_EDGE] = AdlSensor {
            supported: 0,
            value: 55,
        };
        let readings = AdlPmLog::new(&sensors).readings();
        assert!(!readings.any(), "nothing is supported: {readings:?}");
    }

    #[test]
    fn a_second_sensor_stands_in_for_a_missing_first() {
        let mut sensors = empty_log();
        report(&mut sensors, TEMPERATURE_GFX, 58);
        report(&mut sensors, 23, 180);
        let readings = AdlPmLog::new(&sensors).readings();
        assert_eq!(
            readings.get(GpuMetric::Temperature),
            Some(58.0),
            "graphics block"
        );
        assert_eq!(readings.get(GpuMetric::Power), Some(180.0), "chip power");
    }

    #[test]
    fn the_first_sensor_wins_when_both_are_reported() {
        let mut sensors = empty_log();
        report(&mut sensors, TEMPERATURE_EDGE, 60);
        report(&mut sensors, TEMPERATURE_GFX, 58);
        report(&mut sensors, BOARD_POWER, 250);
        report(&mut sensors, 23, 180);
        let readings = AdlPmLog::new(&sensors).readings();
        assert_eq!(readings.get(GpuMetric::Temperature), Some(60.0), "edge");
        assert_eq!(readings.get(GpuMetric::Power), Some(250.0), "board");
    }

    #[test]
    fn a_short_log_reads_what_it_holds() {
        let mut sensors = empty_log();
        report(&mut sensors, TEMPERATURE_EDGE, 60);
        let readings = AdlPmLog::new(&sensors[..10]).readings();
        assert_eq!(readings.get(GpuMetric::Temperature), Some(60.0), "inside");
        assert_eq!(readings.get(GpuMetric::Power), None, "past the end");
    }

    #[test]
    fn memory_in_use_is_converted_to_gibibytes() {
        assert_eq!(AdlPmLog::memory_used(3072), Some(3.0), "3 GiB");
        assert_eq!(AdlPmLog::memory_used(0), Some(0.0), "none");
        assert_eq!(AdlPmLog::memory_used(-1), None, "an error value");
    }
}
