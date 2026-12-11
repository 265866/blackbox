/// An Intel model-specific register blackbox reads. Each is on the read allowlist of the
/// `PawnIO` `IntelMSR` module (`PawnIO.Modules` `IntelMSR.p`, `is_allowed_msr_read`); the
/// addresses are those of Linux's `arch/x86/include/asm/msr-index.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntelMsr {
    /// `IA32_PERF_STATUS`, 0x198, per core: the current performance state, and on family 6
    /// processors from Sandy Bridge on the core voltage the core requests (VID) in bits 47:32.
    PerfStatus,
    /// `IA32_THERM_STATUS`, 0x19C, per core: the core's digital thermal sensor.
    ThermStatus,
    /// `MSR_TEMPERATURE_TARGET`, 0x1A2: the temperature at which the processor throttles
    /// (`TjMax`), which the digital readouts count down from.
    TemperatureTarget,
    /// `IA32_PACKAGE_THERM_STATUS`, 0x1B1: the package's digital thermal sensor.
    PackageThermStatus,
    /// `MSR_PERF_LIMIT_REASONS`, 0x64F, per package: why the cores run below the requested
    /// frequency.
    PerfLimitReasons,
    /// `MSR_RING_PERF_LIMIT_REASONS`, 0x6B1, per package: the same for the ring (uncore).
    RingPerfLimitReasons,
}

impl IntelMsr {
    /// The register's address.
    pub(crate) fn address(self) -> u32 {
        match self {
            Self::PerfStatus => 0x198,
            Self::ThermStatus => 0x19c,
            Self::TemperatureTarget => 0x1a2,
            Self::PackageThermStatus => 0x1b1,
            Self::PerfLimitReasons => 0x64f,
            Self::RingPerfLimitReasons => 0x6b1,
        }
    }

    /// `TjMax` in degrees Celsius from `MSR_TEMPERATURE_TARGET`: bits 23:16, as Linux's
    /// `coretemp.c` and `LibreHardwareMonitor's` `IntelCpu.cs` read it. `None` when the field is
    /// 0, which no processor that reports it uses. The TCC offset in bits 29:24 isn't applied,
    /// as neither of them applies it: the digital readout counts from `TjMax` itself.
    pub(crate) fn tj_max(temperature_target: u64) -> Option<u8> {
        let tj_max = field_u8(temperature_target, 16);
        (tj_max != 0).then_some(tj_max)
    }

    /// The digital readout of `IA32_THERM_STATUS` or `IA32_PACKAGE_THERM_STATUS`: degrees
    /// Celsius below `TjMax`, bits 22:16, when the Reading Valid bit 31 is set (Intel SDM Vol. 3B,
    /// "Thermal Monitoring and Protection").
    pub(crate) fn digital_readout(therm_status: u64) -> Option<u8> {
        let valid = therm_status & (1 << 31) != 0;
        valid.then(|| field_u8(therm_status, 16) & 0x7f)
    }

    /// The temperature in degrees Celsius a digital readout of `readout` degrees below a `TjMax`
    /// of `tj_max` stands for.
    pub(crate) fn temperature(tj_max: u8, readout: u8) -> f64 {
        f64::from(tj_max) - f64::from(readout)
    }

    /// The core voltage the core requests, in volts, from `IA32_PERF_STATUS`: bits 47:32 in
    /// units of 1/8192 V, as the Intel SDM Vol. 4 defines `MSR_PERF_STATUS` for the processors
    /// based on Sandy Bridge and later and `LibreHardwareMonitor's` `IntelCpu.cs` reads it.
    /// `None` when the field is 0, as it is on processors that don't define it.
    pub(crate) fn vid_volts(perf_status: u64) -> Option<f64> {
        let raw = u16::try_from((perf_status >> 32) & 0xffff).unwrap_or(0);
        (raw != 0).then(|| f64::from(raw) / 8192.0)
    }
}

/// The byte of `raw` that starts at bit `shift`.
fn field_u8(raw: u64, shift: u32) -> u8 {
    u8::try_from((raw >> shift) & 0xff).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::IntelMsr;

    #[test]
    fn tj_max_is_bits_23_to_16() {
        assert_eq!(IntelMsr::tj_max(0x0064_0000), Some(100), "a TjMax of 100 C");
        assert_eq!(
            IntelMsr::tj_max(0x0a64_1400),
            Some(100),
            "the TCC offset in bits 29:24 and the low bits don't count"
        );
        assert_eq!(IntelMsr::tj_max(0), None, "0 is no TjMax");
    }

    #[test]
    fn a_readout_counts_only_when_valid() {
        assert_eq!(
            IntelMsr::digital_readout(0x8839_0000),
            Some(0x39),
            "valid, 57 below TjMax; resolution bits 30:27 ignored"
        );
        assert_eq!(
            IntelMsr::digital_readout(0x0839_0000),
            None,
            "bit 31 clear means the reading isn't valid"
        );
        assert_eq!(
            IntelMsr::digital_readout(0x80ff_0000),
            Some(0x7f),
            "bit 23 isn't part of the readout"
        );
    }

    #[test]
    fn the_temperature_is_tj_max_less_the_readout() {
        let readout = IntelMsr::digital_readout(0x8839_0000).expect("valid");
        assert!(
            (IntelMsr::temperature(100, readout) - 43.0).abs() < f64::EPSILON,
            "100 C less 57"
        );
        assert!(
            (IntelMsr::temperature(100, 0) - 100.0).abs() < f64::EPSILON,
            "a readout of 0 is TjMax itself"
        );
    }

    #[test]
    fn vid_is_bits_47_to_32_in_steps_of_1_8192_volt() {
        let volts = IntelMsr::vid_volts(0x0000_2666_0000_2a00).expect("a voltage");
        assert!(
            (volts - f64::from(0x2666) / 8192.0).abs() < 1e-12,
            "0x2666 is about 1.2 V"
        );
        assert!((volts - 1.2).abs() < 0.001, "about 1.2 V: {volts}");
        assert_eq!(
            IntelMsr::vid_volts(0x0000_0000_0000_2a00),
            None,
            "no voltage field"
        );
        assert_eq!(
            IntelMsr::vid_volts(0xffff_0000_0000_0000),
            None,
            "bits 63:48 aren't part of it"
        );
    }

    #[test]
    fn the_addresses_match_msr_index_h() {
        assert_eq!(
            IntelMsr::PerfStatus.address(),
            0x198,
            "MSR_IA32_PERF_STATUS"
        );
        assert_eq!(
            IntelMsr::ThermStatus.address(),
            0x19c,
            "MSR_IA32_THERM_STATUS"
        );
        assert_eq!(
            IntelMsr::TemperatureTarget.address(),
            0x1a2,
            "MSR_IA32_TEMPERATURE_TARGET"
        );
        assert_eq!(
            IntelMsr::PackageThermStatus.address(),
            0x1b1,
            "MSR_IA32_PACKAGE_THERM_STATUS"
        );
        assert_eq!(
            IntelMsr::PerfLimitReasons.address(),
            0x64f,
            "MSR_PERF_LIMIT_REASONS"
        );
        assert_eq!(
            IntelMsr::RingPerfLimitReasons.address(),
            0x6b1,
            "MSR_RING_PERF_LIMIT_REASONS"
        );
    }
}
