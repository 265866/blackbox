use super::chip::{Ite, Layout};

/// One bit per input, in register order. Firmware can change these while we record.
#[derive(Debug, Clone, Copy)]
pub(super) struct Enabled {
    pub(super) voltages: u16,
    pub(super) temperatures: u8,
    pub(super) fans: u8,
}

impl Enabled {
    pub(super) fn read(layout: Layout, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<Self> {
        match layout {
            Layout::Ite {
                kind,
                fans,
                microvolts,
            } => {
                let mut enabled = Self::ite(kind, fans, read)?;
                if microvolts.is_none() {
                    enabled.voltages = 0;
                }
                Some(enabled)
            }
            Layout::Nct6775 | Layout::Nct6776 | Layout::NctDirect { .. } => {
                Self::nuvoton(layout, read)
            }
        }
    }

    /// The high bits of 06h select an entire register bank. Never interpret another
    /// client's bank as sensor data. VBAT at 28h needs a write to refresh, so omit it.
    fn ite(kind: Ite, fan_count: u8, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<Self> {
        if read(0x00)? & 0x81 != 1 {
            return None;
        }
        if matches!(kind, Ite::BankedMultiplexed | Ite::BankedAlternate) && read(0x06)? & 0xe0 != 0
        {
            return None;
        }

        let voltages = u16::from(read(0x50).unwrap_or(0));
        let mut temperatures = ite_temperatures(kind, read);
        if matches!(kind, Ite::Multiplexed | Ite::BankedMultiplexed) {
            let mux = read(0x77).unwrap_or(0);
            for pin in 0..3 {
                if mux & (2 << (2 * pin)) != 0 {
                    temperatures |= 1 << (3 + pin);
                }
            }
        }

        let mut fans = (read(0x13).unwrap_or(0) >> 4) & 7;
        let counters = read(0x0c).unwrap_or(0);
        if kind == Ite::ConfigurableTach {
            fans &= counters;
        }
        fans |= (counters >> 1) & 0x18;
        if fan_count == 6 {
            let sixth = if kind == Ite::BankedAlternate {
                read(0x0b).unwrap_or(0) & 0x08
            } else {
                counters & 0x04
            };
            if sixth != 0 {
                fans |= 0x20;
            }
        }
        fans &= (1 << fan_count) - 1;
        Some(Self {
            voltages,
            temperatures,
            fans,
        })
    }

    /// Use the fixed temperature inputs on the newer Nuvoton chips. Only older
    /// controllers need the six programmable temperature source selectors.
    fn nuvoton(layout: Layout, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<Self> {
        if read(0x40)? & 0x81 != 1 {
            return None;
        }
        let mut enabled = match layout {
            Layout::NctDirect { fans } => Self {
                voltages: 0x7fff,
                temperatures: 0x3f,
                fans: (1 << fans) - 1,
            },
            Layout::Nct6775 | Layout::Nct6776 => Self {
                voltages: 0x01ff,
                temperatures: legacy_temperatures(layout, read),
                fans: if layout == Layout::Nct6775 {
                    0x0f
                } else {
                    0x1f
                },
            },
            Layout::Ite { .. } => return None,
        };
        if read(0x5d).unwrap_or(0) & 1 == 0 {
            enabled.voltages &= !(1 << 8);
        }
        Some(enabled)
    }
}

/// On the IT8686 family, 51h only describes analog inputs. The first three
/// readings can independently come from digital sources selected in bank 2.
/// Use the fixed result registers in bank 0 without changing the bank selector.
fn ite_temperatures(kind: Ite, read: &mut impl FnMut(u16) -> Option<u8>) -> u8 {
    if kind == Ite::BankedMultiplexed {
        return 7;
    }
    let modes = read(0x51).unwrap_or(0);
    let analog = (modes | (modes >> 3)) & 7;
    let digital = modes >> 6;
    if digital != 0 && matches!(kind, Ite::Standard | Ite::Multiplexed) {
        analog | (1 << (digital - 1))
    } else {
        analog
    }
}

fn legacy_temperatures(layout: Layout, read: &mut impl FnMut(u16) -> Option<u8>) -> u8 {
    let controls = [0x18, 0x152, 0x252, 0x628, 0x629, 0x62a];
    let highest_source = if layout == Layout::Nct6775 { 20 } else { 22 };
    let mut enabled = 0;
    for index in 0_u8..6 {
        let source = read(0x621 + u16::from(index)).unwrap_or(0) & 0x1f;
        if !(1..=highest_source).contains(&source) {
            continue;
        }
        if (index == 0 && layout == Layout::Nct6775)
            || read(controls[usize::from(index)]).is_some_and(|mode| mode & 1 == 0)
        {
            enabled |= 1 << index;
        }
    }
    enabled
}
