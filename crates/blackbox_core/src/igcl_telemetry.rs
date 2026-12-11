use crate::counter_rate::CounterRate;
use crate::gpu_metric::{GpuMetric, GpuReadings};
use crate::igcl_item::{IgclItem, IgclQuantity};

/// The items of Intel's `ctl_power_telemetry_t` that the `igcl` source records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IgclTelemetry {
    /// `timeStamp`, in seconds.
    pub timestamp: IgclItem,
    /// `gpuEnergyCounter`, the GPU chip's energy in joules.
    pub gpu_energy: IgclItem,
    /// `totalCardEnergyCounter`, the whole card's energy in joules.
    pub card_energy: IgclItem,
    /// `gpuCurrentClockFrequency`.
    pub gpu_clock: IgclItem,
    /// `gpuCurrentTemperature`.
    pub gpu_temperature: IgclItem,
    /// `globalActivityCounter`, the seconds any part of the GPU was busy.
    pub global_activity: IgclItem,
    /// `vramCurrentClockFrequency`.
    pub vram_clock: IgclItem,
    /// `vramCurrentTemperature`.
    pub vram_temperature: IgclItem,
    /// `fanSpeed[0]`, in RPM or percent.
    pub fan_speed: IgclItem,
}

/// The state that turns successive [`IgclTelemetry`] reads of one GPU into readings: power and
/// utilization come from counters, so each needs the read before.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IgclGpu {
    card_power: CounterRate,
    gpu_power: CounterRate,
    activity: CounterRate,
}

impl IgclTelemetry {
    /// The metrics a GPU that answered with this telemetry can give, by which items it
    /// supports in the units they need. `memory_used` is its video memory in use, if known.
    #[must_use]
    pub fn metrics(&self, memory_used: Option<u64>) -> Vec<GpuMetric> {
        let timed = self.timestamp.value_in(IgclQuantity::Seconds).is_some();
        let joules = |item: &IgclItem| item.value_in(IgclQuantity::Joules).is_some();
        let mut metrics = Vec::new();
        for metric in GpuMetric::ALL {
            let available = match metric {
                GpuMetric::Temperature => self.gpu_temperature.value_in(IgclQuantity::Celsius),
                GpuMetric::MemoryTemperature => {
                    self.vram_temperature.value_in(IgclQuantity::Celsius)
                }
                GpuMetric::GraphicsClock => self.gpu_clock.value_in(IgclQuantity::Megahertz),
                GpuMetric::MemoryClock => self.vram_clock.value_in(IgclQuantity::Megahertz),
                GpuMetric::Fan => self.fan_speed.value_in(IgclQuantity::Percent),
                GpuMetric::FanRpm => self.fan_speed.value_in(IgclQuantity::Rpm),
                GpuMetric::Power => (timed
                    && (joules(&self.card_energy) || joules(&self.gpu_energy)))
                .then_some(0.0),
                GpuMetric::Utilization => (timed
                    && self
                        .global_activity
                        .value_in(IgclQuantity::Seconds)
                        .is_some())
                .then_some(0.0),
                GpuMetric::MemoryUsed => memory_used.map(|_| 0.0),
                GpuMetric::HotspotTemperature | GpuMetric::MemoryUtilization => None,
            };
            if available.is_some() {
                metrics.push(metric);
            }
        }
        metrics
    }
}

impl IgclGpu {
    /// The readings from one telemetry read, and the video memory in use in bytes, if known.
    ///
    /// Power is the card's when the driver counts the card's energy, as Arc cards do, and the
    /// chip's otherwise, as on an integrated GPU. Both need two reads, so the first read has
    /// no power or utilization.
    pub fn readings(&mut self, telemetry: &IgclTelemetry, memory_used: Option<u64>) -> GpuReadings {
        let mut readings = GpuReadings::default();
        let seconds = telemetry.timestamp.value_in(IgclQuantity::Seconds);
        let card = rate(
            &mut self.card_power,
            &telemetry.card_energy,
            IgclQuantity::Joules,
            seconds,
        );
        let gpu = rate(
            &mut self.gpu_power,
            &telemetry.gpu_energy,
            IgclQuantity::Joules,
            seconds,
        );
        let power = if telemetry
            .card_energy
            .value_in(IgclQuantity::Joules)
            .is_some()
        {
            card
        } else {
            gpu
        };
        readings.set(GpuMetric::Power, power);
        let busy = rate(
            &mut self.activity,
            &telemetry.global_activity,
            IgclQuantity::Seconds,
            seconds,
        );
        readings.set(GpuMetric::Utilization, busy.map(|share| share * 100.0));
        readings.set(
            GpuMetric::Temperature,
            telemetry.gpu_temperature.value_in(IgclQuantity::Celsius),
        );
        readings.set(
            GpuMetric::MemoryTemperature,
            telemetry.vram_temperature.value_in(IgclQuantity::Celsius),
        );
        readings.set(
            GpuMetric::GraphicsClock,
            telemetry.gpu_clock.value_in(IgclQuantity::Megahertz),
        );
        readings.set(
            GpuMetric::MemoryClock,
            telemetry.vram_clock.value_in(IgclQuantity::Megahertz),
        );
        readings.set(
            GpuMetric::Fan,
            telemetry.fan_speed.value_in(IgclQuantity::Percent),
        );
        readings.set(
            GpuMetric::FanRpm,
            telemetry.fan_speed.value_in(IgclQuantity::Rpm),
        );
        readings.set(GpuMetric::MemoryUsed, memory_used.map(gibibytes));
        readings
    }
}

/// The change per second of the counter `item`, read as `quantity`, at the timestamp `seconds`.
fn rate(
    counter: &mut CounterRate,
    item: &IgclItem,
    quantity: IgclQuantity,
    seconds: Option<f64>,
) -> Option<f64> {
    counter.update(item.value_in(quantity)?, seconds?)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "video memory in bytes stays far below 2^53, where a float is exact"
)]
fn gibibytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 30)
}

#[cfg(test)]
mod tests {
    use super::{IgclGpu, IgclTelemetry};
    use crate::gpu_metric::GpuMetric;
    use crate::igcl_item::IgclItem;

    const MHZ: u32 = 0;
    const CELSIUS: u32 = 5;
    const JOULES: u32 = 6;
    const SECONDS: u32 = 7;
    const RPM: u32 = 9;
    const PERCENT: u32 = 11;
    const DOUBLE: u32 = 9;

    fn item(units: u32, value: f64) -> IgclItem {
        IgclItem {
            supported: true,
            units,
            data_type: DOUBLE,
            value: value.to_bits(),
        }
    }

    fn telemetry(at: f64, card_joules: f64, busy: f64) -> IgclTelemetry {
        IgclTelemetry {
            timestamp: item(SECONDS, at),
            gpu_energy: item(JOULES, card_joules / 2.0),
            card_energy: item(JOULES, card_joules),
            gpu_clock: item(MHZ, 2400.0),
            gpu_temperature: item(CELSIUS, 64.5),
            global_activity: item(SECONDS, busy),
            vram_clock: item(MHZ, 2187.5),
            vram_temperature: item(CELSIUS, 70.0),
            fan_speed: item(RPM, 1300.0),
        }
    }

    fn close(value: Option<f64>, expected: f64) -> bool {
        value.is_some_and(|value| (value - expected).abs() < 1e-9)
    }

    #[test]
    fn instant_values_are_read_on_the_first_read() {
        let mut gpu = IgclGpu::default();
        let readings = gpu.readings(&telemetry(100.0, 5000.0, 40.0), Some(3 << 30));
        assert_eq!(
            readings.get(GpuMetric::Temperature),
            Some(64.5),
            "temperature"
        );
        assert_eq!(
            readings.get(GpuMetric::MemoryTemperature),
            Some(70.0),
            "memory"
        );
        assert_eq!(
            readings.get(GpuMetric::GraphicsClock),
            Some(2400.0),
            "clock"
        );
        assert_eq!(
            readings.get(GpuMetric::MemoryClock),
            Some(2187.5),
            "memory clock"
        );
        assert_eq!(readings.get(GpuMetric::FanRpm), Some(1300.0), "fan rpm");
        assert_eq!(
            readings.get(GpuMetric::Fan),
            None,
            "the fan is in rpm, not percent"
        );
        assert_eq!(readings.get(GpuMetric::MemoryUsed), Some(3.0), "3 GiB");
        assert_eq!(
            readings.get(GpuMetric::Power),
            None,
            "power needs two reads"
        );
        assert_eq!(
            readings.get(GpuMetric::Utilization),
            None,
            "so does utilization"
        );
    }

    #[test]
    fn counters_become_power_and_utilization() {
        let mut gpu = IgclGpu::default();
        gpu.readings(&telemetry(100.0, 5000.0, 40.0), None);
        let readings = gpu.readings(&telemetry(100.1, 5012.0, 40.075), None);
        assert!(
            close(readings.get(GpuMetric::Power), 120.0),
            "12 J of card energy in 0.1 s: {readings:?}"
        );
        assert!(
            close(readings.get(GpuMetric::Utilization), 75.0),
            "busy 75 ms of 100 ms: {readings:?}"
        );
    }

    #[test]
    fn the_chip_counter_stands_in_for_a_missing_card_counter() {
        let mut gpu = IgclGpu::default();
        let mut first = telemetry(100.0, 5000.0, 40.0);
        first.card_energy.supported = false;
        let mut second = telemetry(100.5, 5010.0, 40.1);
        second.card_energy.supported = false;
        gpu.readings(&first, None);
        let readings = gpu.readings(&second, None);
        assert!(
            close(readings.get(GpuMetric::Power), 10.0),
            "5 J of chip energy in 0.5 s: {readings:?}"
        );
    }

    #[test]
    fn a_rate_limited_repeat_keeps_power_unknown_until_time_moves() {
        let mut gpu = IgclGpu::default();
        gpu.readings(&telemetry(100.0, 5000.0, 40.0), None);
        let repeat = gpu.readings(&telemetry(100.0, 5000.0, 40.0), None);
        assert_eq!(repeat.get(GpuMetric::Power), None, "the same read twice");
        let readings = gpu.readings(&telemetry(100.2, 5010.0, 40.1), None);
        assert!(
            close(readings.get(GpuMetric::Power), 50.0),
            "10 J in 0.2 s since the first read: {readings:?}"
        );
    }

    #[test]
    fn a_percent_fan_and_unsupported_items_read_as_such() {
        let mut gpu = IgclGpu::default();
        let mut reading = telemetry(100.0, 5000.0, 40.0);
        reading.fan_speed = item(PERCENT, 35.0);
        reading.vram_temperature.supported = false;
        let readings = gpu.readings(&reading, None);
        assert_eq!(readings.get(GpuMetric::Fan), Some(35.0), "percent");
        assert_eq!(readings.get(GpuMetric::FanRpm), None, "no rpm");
        assert_eq!(
            readings.get(GpuMetric::MemoryTemperature),
            None,
            "unsupported"
        );
        assert_eq!(readings.get(GpuMetric::MemoryUsed), None, "not given");
    }

    #[test]
    fn metrics_follow_the_supported_items() {
        let full = telemetry(100.0, 5000.0, 40.0);
        assert_eq!(
            full.metrics(Some(1 << 30)),
            [
                GpuMetric::Temperature,
                GpuMetric::MemoryTemperature,
                GpuMetric::Power,
                GpuMetric::GraphicsClock,
                GpuMetric::MemoryClock,
                GpuMetric::Utilization,
                GpuMetric::FanRpm,
                GpuMetric::MemoryUsed,
            ],
            "everything an Arc card reports"
        );
        let integrated = IgclTelemetry {
            timestamp: item(SECONDS, 1.0),
            gpu_energy: item(JOULES, 10.0),
            gpu_clock: item(MHZ, 1100.0),
            ..IgclTelemetry::default()
        };
        assert_eq!(
            integrated.metrics(None),
            [GpuMetric::Power, GpuMetric::GraphicsClock],
            "an integrated GPU without temperature, fan or memory"
        );
        let mut untimed = integrated;
        untimed.timestamp.supported = false;
        assert_eq!(
            untimed.metrics(None),
            [GpuMetric::GraphicsClock],
            "no timestamp, so no rates"
        );
        assert!(
            IgclTelemetry::default().metrics(None).is_empty(),
            "nothing supported"
        );
    }

    #[test]
    fn a_card_counter_in_the_wrong_unit_falls_back_to_the_chips() {
        let mut gpu = IgclGpu::default();
        let mut first = telemetry(100.0, 5000.0, 40.0);
        first.card_energy.units = SECONDS;
        let mut second = telemetry(100.1, 5010.0, 40.1);
        second.card_energy.units = SECONDS;
        gpu.readings(&first, None);
        let readings = gpu.readings(&second, None);
        assert!(
            close(readings.get(GpuMetric::Power), 50.0),
            "the chip's 2500 J to 2505 J in 0.1 s: {:?}",
            readings.get(GpuMetric::Power)
        );

        let mut gpu = IgclGpu::default();
        first.gpu_energy.units = SECONDS;
        second.gpu_energy.units = SECONDS;
        gpu.readings(&first, None);
        let readings = gpu.readings(&second, None);
        assert_eq!(
            readings.get(GpuMetric::Power),
            None,
            "no counter in joules gives no power"
        );
    }
}
