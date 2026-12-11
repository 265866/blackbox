/// One CCD's temperature register on a Zen processor, as Linux's `drivers/hwmon/k10temp.c`
/// reads it (`ZEN_CCD_TEMP_VALID`, `ZEN_CCD_TEMP_MASK`, `k10temp_read_temp`): bit 11 says the
/// reading is valid, and bits 10:0 hold the temperature in eighths of a degree above -49 C.
/// k10temp notes the layout "is not confirmed from chip datasheets".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CcdTemperature(pub(crate) u32);

impl CcdTemperature {
    /// The temperature in degrees Celsius, or `None` when the register doesn't hold a valid
    /// reading: bit 11 clear, as for a CCD the package doesn't have, or all bits set, the PCI
    /// error response `k10temp's` `k10temp_get_ccd_support` warns would pass the valid bit.
    pub(crate) fn celsius(self) -> Option<f64> {
        if self.0 == u32::MAX || self.0 & (1 << 11) == 0 {
            return None;
        }
        Some(f64::from(self.0 & 0x7ff) * 0.125 - 49.0)
    }
}

#[cfg(test)]
mod tests {
    use super::CcdTemperature;

    #[test]
    fn a_valid_reading_is_eighths_above_minus_49() {
        let celsius = CcdTemperature(0x800 | 0x2f0).celsius().expect("valid");
        assert!(
            (celsius - 45.0).abs() < 1e-9,
            "752 / 8 - 49 = 45: {celsius}"
        );
        let celsius = CcdTemperature(0xffff_f800 | 0x188)
            .celsius()
            .expect("valid");
        assert!(celsius.abs() < 1e-9, "bits above 11 don't count: {celsius}");
    }

    #[test]
    fn invalid_readings_are_no_value() {
        assert_eq!(CcdTemperature(0x2f0).celsius(), None, "bit 11 clear");
        assert_eq!(CcdTemperature(0).celsius(), None, "a missing CCD reads 0");
        assert_eq!(
            CcdTemperature(u32::MAX).celsius(),
            None,
            "the PCI error response"
        );
    }
}
