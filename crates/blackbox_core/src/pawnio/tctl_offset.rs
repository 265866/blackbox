/// How far Tctl reads above the die temperature (Tdie) on the first Zen processors.
///
/// AMD set Tctl higher than the die on some family 17h parts so their fans would spin up
/// sooner. Linux's `drivers/hwmon/k10temp.c` (`tctl_offset_table`) and `LibreHardwareMonitor's`
/// `Amd17Cpu.cs` list them by the start of their name. On every other processor Tctl is Tdie,
/// and blackbox records Tctl alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TctlOffset {
    /// Degrees Celsius to subtract from Tctl.
    pub(crate) celsius: f64,
}

/// `k10temp's` `tctl_offset_table`: the name each entry's processors start with, and the offset.
const TABLE: [(&str, f64); 6] = [
    ("AMD Ryzen 5 1600X", 20.0),
    ("AMD Ryzen 7 1700X", 20.0),
    ("AMD Ryzen 7 1800X", 20.0),
    ("AMD Ryzen 7 2700X", 10.0),
    ("AMD Ryzen Threadripper 19", 27.0),
    ("AMD Ryzen Threadripper 29", 27.0),
];

impl TctlOffset {
    /// The offset of the family `family` processor named `brand`, the `CPUID` brand string,
    /// or `None` when Tctl is Tdie. As k10temp does, an entry matches a family 17h processor
    /// whose name contains it.
    pub(crate) fn of(family: u32, brand: &str) -> Option<Self> {
        if family != 0x17 {
            return None;
        }
        TABLE
            .iter()
            .find(|(name, _)| brand.contains(name))
            .map(|&(_, celsius)| Self { celsius })
    }
}

#[cfg(test)]
mod tests {
    use super::TctlOffset;

    fn offset(family: u32, brand: &str) -> Option<f64> {
        TctlOffset::of(family, brand).map(|offset| offset.celsius)
    }

    #[test]
    fn the_first_x_parts_read_20_degrees_high() {
        assert_eq!(
            offset(0x17, "AMD Ryzen 7 1800X Eight-Core Processor"),
            Some(20.0),
            "1800X"
        );
        assert_eq!(
            offset(0x17, "AMD Ryzen 7 2700X Eight-Core Processor"),
            Some(10.0),
            "2700X"
        );
        assert_eq!(
            offset(0x17, "AMD Ryzen Threadripper 2990WX 32-Core Processor"),
            Some(27.0),
            "Threadripper 29xx"
        );
    }

    #[test]
    fn other_parts_have_no_offset() {
        assert_eq!(
            offset(0x17, "AMD Ryzen 7 1700 Eight-Core Processor"),
            None,
            "the non-X 1700"
        );
        assert_eq!(
            offset(0x17, "AMD Ryzen 5 3600 6-Core Processor"),
            None,
            "Zen 2"
        );
        assert_eq!(
            offset(0x19, "AMD Ryzen 7 1800X"),
            None,
            "the table is for family 17h only"
        );
    }
}
