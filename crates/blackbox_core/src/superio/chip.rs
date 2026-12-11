/// The hardware monitor interface exposed by a Super I/O chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// ITE environment controller, with the monitor in bank zero.
    Ite,
    /// Nuvoton monitor, with the bank in the high byte of a register address.
    Nuvoton,
}

/// An identified chip and the register layout shared by its compatible revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chip {
    pub(super) id: u16,
    name: &'static str,
    pub(super) layout: Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Ite {
        /// Linux and the extended it87 driver disagree on the IT8790E ADC step.
        /// Leave its voltages out while retaining the other inputs.
        microvolts: Option<u16>,
        fans: u8,
        kind: Ite,
    },
    Nct6775,
    Nct6776,
    NctDirect {
        fans: u8,
    },
}

/// Some ITE controllers can use an eight-bit tachometer or multiplex extra temperature
/// inputs with voltage inputs. Newer chips also bank the sensor registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ite {
    ConfigurableTach,
    Standard,
    Multiplexed,
    BankedMultiplexed,
    BankedAlternate,
}

impl Chip {
    /// Identifies the combined bytes at configuration registers 20h and 21h.
    ///
    /// ITE uses both bytes as the model. The Nuvoton IDs in Linux's
    /// `drivers/hwmon/nct6775-platform.c` reserve the low three bits for revisions.
    /// The ADC step and tachometer capabilities follow the device table in
    /// `frankcrawford/it87` at `894c4107`.
    #[must_use]
    pub fn identify(id: u16) -> Option<Self> {
        use Ite::{BankedAlternate, BankedMultiplexed, ConfigurableTach, Multiplexed, Standard};
        use Layout::{Nct6775, Nct6776, NctDirect};

        let ite = |microvolts, fans, kind| Layout::Ite {
            microvolts: Some(microvolts),
            fans,
            kind,
        };
        let (name, layout) = match id {
            0x8603 => ("IT8603E", ite(12_000, 3, Standard)),
            0x8606 => ("IT8606E", ite(12_000, 3, Standard)),
            0x8607 => ("IT8607E", ite(12_000, 3, Standard)),
            0x8613 => ("IT8613E", ite(11_000, 5, Standard)),
            0x8620 => ("IT8620E", ite(12_000, 6, Multiplexed)),
            0x8622 => ("IT8622E", ite(12_000, 5, Standard)),
            0x8623 => ("IT8623E", ite(12_000, 3, Standard)),
            0x8625 => ("IT8625E", ite(11_000, 6, BankedAlternate)),
            0x8628 => ("IT8628E", ite(12_000, 6, Multiplexed)),
            0x8655 => ("IT8655E", ite(10_900, 3, BankedAlternate)),
            0x8665 => ("IT8665E", ite(10_900, 6, BankedAlternate)),
            0x8686 => ("IT8686E", ite(12_000, 6, BankedMultiplexed)),
            0x8688 => ("IT8688E", ite(12_000, 6, BankedMultiplexed)),
            0x8689 => ("IT8689E", ite(12_000, 6, BankedMultiplexed)),
            0x8695 => ("IT87952E", ite(11_000, 3, Standard)),
            0x8696 => ("IT8696E", ite(12_000, 6, BankedMultiplexed)),
            0x8698 => ("IT8698E", ite(12_000, 6, BankedMultiplexed)),
            0x8716 => ("IT8716F", ite(16_000, 5, ConfigurableTach)),
            0x8718 => ("IT8718F", ite(16_000, 5, ConfigurableTach)),
            0x8720 => ("IT8720F", ite(16_000, 5, ConfigurableTach)),
            0x8721 => ("IT8721F", ite(12_000, 5, ConfigurableTach)),
            0x8726 => ("IT8726F", ite(16_000, 5, ConfigurableTach)),
            0x8728 => ("IT8728F", ite(12_000, 5, Standard)),
            0x8732 => ("IT8732F", ite(10_900, 4, Standard)),
            0x8733 => ("IT8792E", ite(11_000, 3, Standard)),
            0x8736 => ("IT8736F", ite(10_900, 4, Standard)),
            0x8738 => ("IT8738E", ite(10_900, 3, Standard)),
            0x8771 => ("IT8771E", ite(12_000, 3, Standard)),
            0x8772 => ("IT8772E", ite(12_000, 3, Standard)),
            0x8781 => ("IT8781F", ite(16_000, 3, ConfigurableTach)),
            0x8782 => ("IT8782F", ite(16_000, 3, ConfigurableTach)),
            0x8783 => ("IT8783E", ite(16_000, 3, ConfigurableTach)),
            0x8785 => ("IT8785E", ite(12_000, 3, Standard)),
            0x8786 => ("IT8786E", ite(12_000, 3, Standard)),
            0x8790 => (
                "IT8790E",
                Layout::Ite {
                    microvolts: None,
                    fans: 3,
                    kind: Standard,
                },
            ),
            _ => match id & 0xfff8 {
                0xb470 => ("NCT6775F", Nct6775),
                0xc330 => ("NCT6776F", Nct6776),
                0xc560 => ("NCT6779D", NctDirect { fans: 5 }),
                0xc800 => ("NCT6791D", NctDirect { fans: 6 }),
                0xc910 => ("NCT6792D", NctDirect { fans: 6 }),
                0xd120 => ("NCT6793D", NctDirect { fans: 6 }),
                0xd350 => ("NCT6795D", NctDirect { fans: 6 }),
                0xd420 => ("NCT6796D", NctDirect { fans: 7 }),
                0xd450 => ("NCT6797D", NctDirect { fans: 7 }),
                0xd428 => ("NCT6798D", NctDirect { fans: 7 }),
                0xd800 => ("NCT6799D", NctDirect { fans: 7 }),
                _ => return None,
            },
        };
        Some(Self { id, name, layout })
    }

    /// The interface the caller must verify before reading monitor registers.
    #[must_use]
    pub fn family(self) -> Family {
        match self.layout {
            Layout::Ite { .. } => Family::Ite,
            Layout::Nct6775 | Layout::Nct6776 | Layout::NctDirect { .. } => Family::Nuvoton,
        }
    }

    /// The name of the compatible model. Some chips share an ID, such as IT8792E and IT8795E.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.name
    }
}
