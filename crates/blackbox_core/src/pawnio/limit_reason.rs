/// One status bit of a limit-reasons register, by the name its specification gives it.
///
/// Only the status bits, which say what limits the frequency now, are read. The log bits above
/// them are sticky until software clears them, which is a write, so they are left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LimitReason {
    /// The bit's position.
    pub(crate) bit: u8,
    /// The last part of its channel's key, such as `pl1`.
    pub(crate) name: &'static str,
}

impl LimitReason {
    /// 1 when the bit is set in `raw`, 0 when it isn't.
    pub(crate) fn value(self, raw: u64) -> f64 {
        if raw & (1 << self.bit) == 0 { 0.0 } else { 1.0 }
    }
}

/// The status bits of `MSR_PERF_LIMIT_REASONS` (0x64F), as the Intel SDM Vol. 4 defines them
/// for the 6th generation Core processors (Skylake) and later, in the table "Additional MSRs
/// Supported by 6th Generation Intel Core Processors Based on Skylake Microarchitecture". Each
/// status bit has a log bit 16 places above it, which isn't read.
pub(crate) const PERF_LIMIT_REASONS: [LimitReason; 11] = [
    reason(0, "prochot"),
    reason(1, "thermal"),
    reason(4, "residency_state_regulation"),
    reason(5, "running_average_thermal_limit"),
    reason(6, "vr_thermal_alert"),
    reason(7, "vr_thermal_design_current"),
    reason(8, "other"),
    reason(10, "pl1"),
    reason(11, "pl2"),
    reason(12, "max_turbo_limit"),
    reason(13, "turbo_transition_attenuation"),
];

/// The status bits of `MSR_RING_PERF_LIMIT_REASONS` (0x6B1), as Linux's turbostat decodes them
/// (`print_perf_limit`, `PLR_RING`): `PROCHOT`, `ThermStatus`, `VR-Therm`, `Amps`, `PkgPwrL1`
/// and `PkgPwrL2`.
pub(crate) const RING_LIMIT_REASONS: [LimitReason; 6] = [
    reason(0, "prochot"),
    reason(1, "thermal"),
    reason(6, "vr_thermal_alert"),
    reason(8, "amps"),
    reason(10, "pl1"),
    reason(11, "pl2"),
];

const fn reason(bit: u8, name: &'static str) -> LimitReason {
    LimitReason { bit, name }
}

#[cfg(test)]
mod tests {
    use super::{LimitReason, PERF_LIMIT_REASONS, RING_LIMIT_REASONS};

    fn active(reasons: &[LimitReason], raw: u64) -> Vec<&'static str> {
        let mut names = Vec::new();
        for reason in reasons {
            if reason.value(raw) > 0.0 {
                names.push(reason.name);
            }
        }
        names
    }

    #[test]
    fn the_status_bits_name_what_limits_the_cores() {
        assert_eq!(
            active(&PERF_LIMIT_REASONS, 0x0000_0c01),
            ["prochot", "pl1", "pl2"],
            "bits 0, 10 and 11"
        );
        assert_eq!(
            active(&PERF_LIMIT_REASONS, 0x0000_1000),
            ["max_turbo_limit"],
            "bit 12, as an i7-7700 reports under a multi-core turbo limit"
        );
        assert_eq!(
            active(&PERF_LIMIT_REASONS, 0x3d00_0000),
            Vec::<&str>::new(),
            "log bits alone, 24 to 29, are no active limit"
        );
        assert_eq!(
            active(&PERF_LIMIT_REASONS, 0x0000_c20c),
            Vec::<&str>::new(),
            "reserved bits 2, 3, 9, 14 and 15 name nothing"
        );
    }

    #[test]
    fn the_ring_bits_follow_turbostat() {
        assert_eq!(
            active(&RING_LIMIT_REASONS, 0x0000_0d43),
            [
                "prochot",
                "thermal",
                "vr_thermal_alert",
                "amps",
                "pl1",
                "pl2"
            ],
            "every ring status bit"
        );
        assert_eq!(
            active(&RING_LIMIT_REASONS, 0x0000_3030),
            Vec::<&str>::new(),
            "bits the ring register doesn't define"
        );
    }

    #[test]
    fn every_name_is_distinct_and_a_status_bit() {
        for reasons in [&PERF_LIMIT_REASONS[..], &RING_LIMIT_REASONS[..]] {
            for (index, reason) in reasons.iter().enumerate() {
                assert!(reason.bit < 16, "{} is a status bit", reason.name);
                assert!(
                    reasons[index + 1..]
                        .iter()
                        .all(|other| other.name != reason.name && other.bit != reason.bit),
                    "{} appears once",
                    reason.name
                );
            }
        }
    }
}
