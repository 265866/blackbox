use crate::channel::{Channel, Prominence};
use crate::unit::Unit;

/// One reading that AMD's and Intel's GPU libraries give, keyed as NVML's channels are, so
/// `amdgpu0.temperature`, `intelgpu0.temperature` and `gpu0.temperature` measure the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuMetric {
    /// The GPU's temperature: the die's edge sensor where there are several.
    Temperature,
    /// The hottest point on the die, which AMD calls the junction or hotspot temperature.
    HotspotTemperature,
    /// The video memory's temperature.
    MemoryTemperature,
    /// The power the board, or the GPU alone where the board's isn't reported, draws.
    Power,
    /// The graphics clock.
    GraphicsClock,
    /// The video memory clock.
    MemoryClock,
    /// How busy the graphics engine is.
    Utilization,
    /// How busy the memory controller is.
    MemoryUtilization,
    /// The fan's duty cycle, as NVML's `fan` reports it.
    Fan,
    /// The fan's speed.
    FanRpm,
    /// The dedicated video memory in use.
    MemoryUsed,
}

impl GpuMetric {
    /// Every metric, in the order a source lists a GPU's channels.
    pub const ALL: [Self; 11] = [
        Self::Temperature,
        Self::HotspotTemperature,
        Self::MemoryTemperature,
        Self::Power,
        Self::GraphicsClock,
        Self::MemoryClock,
        Self::Utilization,
        Self::MemoryUtilization,
        Self::Fan,
        Self::FanRpm,
        Self::MemoryUsed,
    ];

    /// The part of the channel key after the GPU, such as `clock.graphics`. The ones NVML also
    /// reads use NVML's names.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Temperature => "temperature",
            Self::HotspotTemperature => "temperature.hotspot",
            Self::MemoryTemperature => "temperature.memory",
            Self::Power => "power",
            Self::GraphicsClock => "clock.graphics",
            Self::MemoryClock => "clock.memory",
            Self::Utilization => "utilization",
            Self::MemoryUtilization => "memory_utilization",
            Self::Fan => "fan",
            Self::FanRpm => "fan.rpm",
            Self::MemoryUsed => "memory.used",
        }
    }

    /// What its values measure.
    #[must_use]
    pub fn unit(self) -> Unit {
        match self {
            Self::Temperature | Self::HotspotTemperature | Self::MemoryTemperature => Unit::Celsius,
            Self::Power => Unit::Watts,
            Self::GraphicsClock | Self::MemoryClock => Unit::Megahertz,
            Self::Utilization | Self::MemoryUtilization | Self::Fan => Unit::Percent,
            Self::FanRpm => Unit::Rpm,
            Self::MemoryUsed => Unit::Gibibytes,
        }
    }

    /// Whether `blackbox tail` shows it by default: the same three NVML's GPUs show.
    #[must_use]
    pub fn prominence(self) -> Prominence {
        match self {
            Self::Temperature | Self::Power | Self::GraphicsClock => Prominence::Summary,
            Self::HotspotTemperature
            | Self::MemoryTemperature
            | Self::MemoryClock
            | Self::Utilization
            | Self::MemoryUtilization
            | Self::Fan
            | Self::FanRpm
            | Self::MemoryUsed => Prominence::Detail,
        }
    }

    /// The channel of this metric for the GPU `gpu`, such as `amdgpu0`, read by `source`.
    #[must_use]
    pub fn channel(self, gpu: &str, source: &str) -> Channel {
        Channel::new(
            &format!("{gpu}.{}", self.key()),
            self.unit(),
            source,
            self.prominence(),
        )
    }

    fn slot(self) -> usize {
        match self {
            Self::Temperature => 0,
            Self::HotspotTemperature => 1,
            Self::MemoryTemperature => 2,
            Self::Power => 3,
            Self::GraphicsClock => 4,
            Self::MemoryClock => 5,
            Self::Utilization => 6,
            Self::MemoryUtilization => 7,
            Self::Fan => 8,
            Self::FanRpm => 9,
            Self::MemoryUsed => 10,
        }
    }
}

/// One read of a GPU: a value, or none, for each [`GpuMetric`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GpuReadings {
    values: [Option<f64>; GpuMetric::ALL.len()],
}

impl GpuReadings {
    /// The value of `metric`, or `None` when the GPU didn't give one.
    #[must_use]
    pub fn get(&self, metric: GpuMetric) -> Option<f64> {
        self.values[metric.slot()]
    }

    /// Sets the value of `metric`.
    pub fn set(&mut self, metric: GpuMetric, value: Option<f64>) {
        self.values[metric.slot()] = value;
    }

    /// Whether any metric has a value.
    #[must_use]
    pub fn any(&self) -> bool {
        self.values.iter().any(Option::is_some)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{GpuMetric, GpuReadings};
    use crate::channel::Prominence;
    use crate::unit::Unit;

    #[test]
    fn every_metric_has_its_own_key_and_slot() {
        let keys: HashSet<&str> = GpuMetric::ALL.iter().map(|metric| metric.key()).collect();
        assert_eq!(keys.len(), GpuMetric::ALL.len(), "keys repeat: {keys:?}");
        let slots: HashSet<usize> = GpuMetric::ALL.iter().map(|metric| metric.slot()).collect();
        assert_eq!(slots.len(), GpuMetric::ALL.len(), "slots repeat: {slots:?}");
        assert!(
            slots.iter().all(|&slot| slot < GpuMetric::ALL.len()),
            "a slot is out of range: {slots:?}"
        );
    }

    #[test]
    fn shared_metrics_use_the_nvml_source_keys_and_units() {
        let shared = [
            (GpuMetric::Temperature, "temperature", Unit::Celsius),
            (GpuMetric::Power, "power", Unit::Watts),
            (GpuMetric::GraphicsClock, "clock.graphics", Unit::Megahertz),
            (GpuMetric::MemoryClock, "clock.memory", Unit::Megahertz),
            (GpuMetric::Utilization, "utilization", Unit::Percent),
            (
                GpuMetric::MemoryUtilization,
                "memory_utilization",
                Unit::Percent,
            ),
            (GpuMetric::Fan, "fan", Unit::Percent),
        ];
        for (metric, key, unit) in shared {
            assert_eq!(metric.key(), key, "{metric:?}");
            assert_eq!(metric.unit(), unit, "{metric:?}");
        }
    }

    #[test]
    fn a_channel_is_named_after_its_gpu_and_metric() {
        let channel = GpuMetric::HotspotTemperature.channel("amdgpu1", "adl");
        assert_eq!(channel.key, "amdgpu1.temperature.hotspot", "key");
        assert_eq!(channel.source, "adl", "source");
        assert_eq!(channel.unit, Unit::Celsius, "unit");
        assert_eq!(channel.prominence, Prominence::Detail, "prominence");
        assert_eq!(
            GpuMetric::Power.channel("intelgpu0", "igcl").prominence,
            Prominence::Summary,
            "power is a summary channel, as NVML's is"
        );
    }

    #[test]
    fn readings_keep_each_metric_apart() {
        let mut readings = GpuReadings::default();
        assert!(!readings.any(), "a new reading is empty");
        readings.set(GpuMetric::FanRpm, Some(1200.0));
        assert_eq!(
            readings.get(GpuMetric::FanRpm),
            Some(1200.0),
            "the set metric"
        );
        assert_eq!(readings.get(GpuMetric::Fan), None, "another metric");
        assert!(readings.any(), "one value set");
    }
}
