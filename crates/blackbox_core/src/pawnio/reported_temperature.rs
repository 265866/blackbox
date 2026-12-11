/// AMD's reported temperature control register on Zen processors (family 17h, 19h and 1Ah), at
/// `ZEN_REPORTED_TEMP_CTRL_BASE` in the System Management Network, which reports Tctl.
///
/// The layout is Linux's `drivers/hwmon/k10temp.c` (`get_raw_temp`), which
/// `LibreHardwareMonitor's` `Amd17Cpu.cs` follows: the temperature in eighths of a degree in bits
/// 31:21, 49 degrees too high when `CUR_TEMP_RANGE_SEL` (bit 19) is set or `CUR_TEMP_TJ_SEL`
/// (bits 17:16) is 3. k10temp says Tctl "is a non-physical temperature on an arbitrary scale";
/// AMD's fan control reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReportedTemperature(pub(crate) u32);

impl ReportedTemperature {
    /// The register's SMN address, `ZEN_REPORTED_TEMP_CTRL_BASE`.
    pub(crate) const ADDRESS: u32 = 0x0005_9800;

    /// Tctl in degrees Celsius.
    pub(crate) fn tctl(self) -> f64 {
        let eighths = f64::from(self.0 >> 21);
        let range_sel = self.0 & (1 << 19) != 0;
        let tj_sel = (self.0 >> 16) & 0b11 == 0b11;
        let celsius = eighths * 0.125;
        if range_sel || tj_sel {
            celsius - 49.0
        } else {
            celsius
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReportedTemperature;

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-9
    }

    #[test]
    fn tctl_is_eighths_of_a_degree_in_bits_31_to_21() {
        assert!(
            close(ReportedTemperature(360 << 21).tctl(), 45.0),
            "360 eighths is 45 C"
        );
        assert!(
            close(
                ReportedTemperature((361 << 21) | (0x1f_ffff & !0xb_0000)).tctl(),
                45.125
            ),
            "the low bits other than 19 and 17:16 don't count"
        );
    }

    #[test]
    fn range_sel_or_tj_sel_take_49_degrees_off() {
        let raw = 760 << 21;
        assert!(
            close(ReportedTemperature(raw).tctl(), 95.0),
            "no adjustment"
        );
        assert!(
            close(ReportedTemperature(raw | (1 << 19)).tctl(), 46.0),
            "RANGE_SEL"
        );
        assert!(
            close(ReportedTemperature(raw | (0b11 << 16)).tctl(), 46.0),
            "TJ_SEL of 3"
        );
        assert!(
            close(ReportedTemperature(raw | (0b01 << 16)).tctl(), 95.0),
            "TJ_SEL of 1 isn't the adjustment"
        );
    }

    #[test]
    fn an_adjusted_reading_can_go_below_zero() {
        assert!(
            close(ReportedTemperature((8 << 21) | (1 << 19)).tctl(), -48.0),
            "kept as read; k10temp clamps to 0 only for display"
        );
    }
}
