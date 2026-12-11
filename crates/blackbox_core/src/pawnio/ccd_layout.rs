use crate::pawnio::reported_temperature::ReportedTemperature;

/// Where a Zen processor keeps its CCD temperature registers in the System Management Network,
/// and how many there can be.
///
/// The offsets and counts are those of Linux's `drivers/hwmon/k10temp.c` (`k10temp_probe`:
/// `ccd_offset` and the limit passed to `k10temp_get_ccd_support`), per family and model. A
/// model k10temp doesn't list gets no CCD temperatures, only Tctl.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CcdLayout {
    /// The offset of the first CCD's register from `ZEN_REPORTED_TEMP_CTRL_BASE`.
    pub(crate) offset: u32,
    /// The most CCDs the model can have.
    pub(crate) max: u8,
}

impl CcdLayout {
    /// The layout of family `family`, model `model`, or `None` when k10temp reads no CCD
    /// temperatures on it.
    pub(crate) fn of(family: u32, model: u32) -> Option<Self> {
        let layout = |offset, max| Some(Self { offset, max });
        match (family, model) {
            (0x17, 0x01 | 0x08 | 0x11 | 0x18) => layout(0x154, 4),
            (0x17, 0x31 | 0x47 | 0x60 | 0x68 | 0x71) | (0x19, 0x00 | 0x01 | 0x08 | 0x21) => {
                layout(0x154, 8)
            }
            (0x19, 0x50..=0x5f) => layout(0x154, 8),
            (0x17, 0xa0..=0xaf) | (0x19, 0x40..=0x4f) => layout(0x300, 8),
            (0x19, 0x60..=0x7f) | (0x1a, 0x40..=0x4f) => layout(0x308, 8),
            (0x19, 0x10..=0x1f | 0xa0..=0xaf) => layout(0x300, 12),
            (0x1a, 0x00..=0x1f) => layout(0x1f0, 16),
            _ => None,
        }
    }

    /// The SMN address of CCD `index`'s register.
    pub(crate) fn address(self, index: u8) -> u32 {
        ReportedTemperature::ADDRESS + self.offset + u32::from(index) * 4
    }
}

#[cfg(test)]
mod tests {
    use super::CcdLayout;

    #[test]
    fn zen_2_and_3_desktops_start_at_0x154() {
        let matisse = CcdLayout::of(0x17, 0x71).expect("Zen 2 desktop");
        assert_eq!(matisse.address(0), 0x0005_9954, "F17H_M70H_CCD1_TEMP");
        assert_eq!(matisse.address(1), 0x0005_9958, "4 bytes apart");
        assert_eq!(matisse.max, 8, "up to 8");
        assert_eq!(
            CcdLayout::of(0x19, 0x21),
            Some(matisse),
            "Vermeer as Matisse"
        );
        assert_eq!(
            CcdLayout::of(0x17, 0x08).map(|layout| layout.max),
            Some(4),
            "Zen+ reads 4"
        );
    }

    #[test]
    fn zen_4_and_5_desktops_start_at_0x308() {
        let raphael = CcdLayout::of(0x19, 0x61).expect("Zen 4 desktop");
        assert_eq!(raphael.address(0), 0x0005_9b08, "F17H_M61H_CCD1_TEMP");
        assert_eq!(
            CcdLayout::of(0x1a, 0x44),
            Some(raphael),
            "Granite Ridge as Raphael"
        );
    }

    #[test]
    fn servers_have_more_ccds() {
        let genoa = CcdLayout::of(0x19, 0x11).expect("Genoa");
        assert_eq!((genoa.offset, genoa.max), (0x300, 12), "Genoa");
        let turin = CcdLayout::of(0x1a, 0x02).expect("Turin");
        assert_eq!(turin.address(0), 0x0005_99f0, "F1AH_M00H_CCD1_TEMP");
        assert_eq!(turin.max, 16, "up to 16");
    }

    #[test]
    fn models_k10temp_doesnt_list_have_no_ccds() {
        assert_eq!(CcdLayout::of(0x17, 0x20), None, "Dali");
        assert_eq!(CcdLayout::of(0x1a, 0x60), None, "a Zen 5 model not listed");
        assert_eq!(CcdLayout::of(0x15, 0x71), None, "not a Zen family");
    }
}
