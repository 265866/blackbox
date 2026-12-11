use super::chip::{Chip, Ite, Layout};
use super::enabled::Enabled;
use super::wiring::Wiring;
use crate::channel::Prominence;
use crate::pawnio::{Lane, PlannedChannel};
use crate::unit::Unit;

/// The channels of one monitor, ordered by input rather than by which samples
/// happen to be available at startup.
#[derive(Debug)]
pub struct Sensors {
    layout: Layout,
    channels: Vec<PlannedChannel>,
    inputs: Vec<Input>,
}

#[derive(Debug, Clone, Copy)]
enum Input {
    Voltage { pin: u8, multiplier: f64 },
    Temperature(u8),
    Fan { pin: u8, known: bool },
}

impl Sensors {
    /// Plans reads for a verified chip at `slot`. Returns `None` for a stopped or
    /// inaccessible monitor or if no supported inputs are enabled.
    ///
    /// The caller verifies the hardware identity and supplies the two baseboard
    /// strings from firmware. An unrecognized baseboard still has numbered inputs.
    /// Voltages on those channels are measured at the ADC, before board scaling.
    #[must_use]
    pub fn probe(
        chip: Chip,
        slot: u8,
        manufacturer: &str,
        product: &str,
        mut read: impl FnMut(u16) -> Option<u8>,
    ) -> Option<Self> {
        let enabled = Enabled::read(chip.layout, &mut read)?;
        let wiring = Wiring::identify(chip, manufacturer, product);
        let mut sensors = Self {
            layout: chip.layout,
            channels: Vec::new(),
            inputs: Vec::new(),
        };
        for pin in 0..15 {
            if enabled.voltages & (1 << pin) == 0 {
                continue;
            }
            let rail = wiring.rail(pin);
            let key = rail.map_or_else(
                || format!("board.{slot}.voltage.{pin}"),
                |rail| format!("board.{slot}.{}", rail.key),
            );
            let multiplier = rail.map_or(1.0, |rail| rail.multiplier);
            let prominence = if rail.is_some_and(|rail| rail.key == "vcore") {
                Prominence::Summary
            } else {
                Prominence::Detail
            };
            sensors.push(Input::Voltage { pin, multiplier }, key, prominence);
        }
        for pin in 0..6 {
            if enabled.temperatures & (1 << pin) == 0 {
                continue;
            }
            let number = pin + 1;
            let temperature = wiring.temperature(number);
            let key = temperature.map_or_else(
                || format!("board.{slot}.temperature.{number}"),
                |name| format!("board.{slot}.{name}.temperature"),
            );
            let prominence = if temperature == Some("vrm") {
                Prominence::Summary
            } else {
                Prominence::Detail
            };
            sensors.push(Input::Temperature(pin), key, prominence);
        }
        for pin in 0..7 {
            if enabled.fans & (1 << pin) == 0 {
                continue;
            }
            let number = pin + 1;
            let header = wiring.header(number);
            let key = header.map_or_else(
                || format!("board.{slot}.fan.{number}"),
                |name| format!("board.{slot}.fan.{name}"),
            );
            let prominence = if header == Some("cpu") {
                Prominence::Summary
            } else {
                Prominence::Detail
            };
            sensors.push(
                Input::Fan {
                    pin,
                    known: header.is_some(),
                },
                key,
                prominence,
            );
        }
        (!sensors.inputs.is_empty()).then_some(sensors)
    }

    fn push(&mut self, input: Input, key: String, prominence: Prominence) {
        let unit = match input {
            Input::Voltage { .. } => Unit::Volts,
            Input::Temperature(_) => Unit::Celsius,
            Input::Fan { .. } => Unit::Rpm,
        };
        self.inputs.push(input);
        self.channels.push(PlannedChannel {
            lane: Lane::Slow,
            unit,
            prominence,
            key,
        });
    }

    /// The monitor's channels, in the order returned by [`Self::read`].
    #[must_use]
    pub fn channels(&self) -> &[PlannedChannel] {
        &self.channels
    }

    /// Samples the planned channels. A missing byte, disabled input, or unsupported
    /// mode produces `None`. Zero RPM means no pulses on a mapped header or on a
    /// numbered input that has previously reported rotation.
    #[must_use]
    pub fn read(&mut self, mut read: impl FnMut(u16) -> Option<u8>) -> Vec<Option<f64>> {
        let Some(enabled) = Enabled::read(self.layout, &mut read) else {
            return vec![None; self.inputs.len()];
        };
        let mut values = Vec::with_capacity(self.inputs.len());
        for input in &mut self.inputs {
            let value = match *input {
                Input::Voltage { pin, multiplier } if enabled.voltages & (1 << pin) != 0 => {
                    voltage(self.layout, pin, &mut read).map(|volts| volts * multiplier)
                }
                Input::Temperature(pin) if enabled.temperatures & (1 << pin) != 0 => {
                    temperature(self.layout, pin, &mut read)
                }
                Input::Fan { pin, ref mut known } if enabled.fans & (1 << pin) != 0 => {
                    let rpm = match self.layout {
                        Layout::Ite { kind, .. } => ite_fan(kind, pin, &mut read),
                        Layout::Nct6775 | Layout::Nct6776 | Layout::NctDirect { .. } => {
                            nuvoton_fan(self.layout, pin, &mut read)
                        }
                    };
                    *known |= rpm.is_some_and(|rate| rate > 0.0);
                    rpm.filter(|_| *known)
                }
                Input::Voltage { .. } | Input::Temperature(_) | Input::Fan { .. } => None,
            };
            values.push(value);
        }
        values
    }
}

fn voltage(layout: Layout, pin: u8, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<f64> {
    let (register, step) = match layout {
        Layout::Ite { microvolts, .. } => (0x20 + u16::from(pin), microvolts?),
        Layout::Nct6775 | Layout::Nct6776 => {
            let base = if pin < 7 { 0x20 } else { 0x550 - 7 };
            (base + u16::from(pin), 8_000)
        }
        Layout::NctDirect { .. } => (0x480 + u16::from(pin), 8_000),
    };
    let raw = read(register)?;
    (1..=254)
        .contains(&raw)
        .then(|| f64::from(raw) * f64::from(step) / 1_000_000.0)
}

fn temperature(layout: Layout, pin: u8, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<f64> {
    let register = match layout {
        Layout::Ite { .. } => 0x29 + u16::from(pin),
        Layout::Nct6775 | Layout::Nct6776 => {
            [0x27, 0x150, 0x250, 0x62b, 0x62c, 0x62d][usize::from(pin)]
        }
        Layout::NctDirect { .. } => 0x490 + u16::from(pin),
    };
    let raw = read(register)?;
    (1..=126).contains(&raw).then(|| f64::from(raw))
}

/// ITE tachometers are read low byte first. Their 16-bit
/// mode has a fixed divisor of two. Counts below 64 are outside the useful
/// range in `LibreHardwareMonitor`'s `IT87XX.cs`.
fn ite_fan(kind: Ite, pin: u8, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<f64> {
    let (low, high) = match pin {
        0..=2 => (0x0d + u16::from(pin), 0x18 + u16::from(pin)),
        3 => (0x80, 0x81),
        4 => (0x82, 0x83),
        5 if kind == Ite::BankedAlternate => (0x93, 0x94),
        5 => (0x4c, 0x4d),
        _ => return None,
    };
    let count = u16::from_le_bytes([read(low)?, read(high)?]);
    match count {
        0..=63 => None,
        0xffff => Some(0.0),
        _ => Some(675_000.0 / f64::from(count)),
    }
}

/// The NCT6779D and newer chips expose RPM directly. The older layouts use
/// different counter widths, as documented by Linux's `nct6775-core.c`.
/// It takes at least 21 ticks to fit 1,350,000 / count into a 16-bit RPM field.
fn nuvoton_fan(layout: Layout, pin: u8, read: &mut impl FnMut(u16) -> Option<u8>) -> Option<f64> {
    let register = match layout {
        Layout::NctDirect { .. } if pin == 6 => 0x4ce,
        Layout::NctDirect { .. } => 0x4c0 + 2 * u16::from(pin),
        Layout::Nct6775 | Layout::Nct6776 => 0x630 + 2 * u16::from(pin),
        Layout::Ite { .. } => return None,
    };
    let high = read(register)?;
    let low = read(register + 1)?;
    let word = u16::from_be_bytes([high, low]);
    match layout {
        Layout::NctDirect { .. } => (u32::from(word) <= 1_350_000 / 21).then(|| f64::from(word)),
        Layout::Nct6775 if matches!(word, 0 | 0xffff) => Some(0.0),
        Layout::Nct6775 => {
            let dividers = read(0x506 + u16::from(pin / 2))?;
            let shift = (dividers >> (4 * (pin % 2))) & 7;
            let count = u32::from(word) << shift;
            (count >= 21).then(|| 1_350_000.0 / f64::from(count))
        }
        Layout::Nct6776 => {
            let count = (u16::from(high) << 5) | u16::from(low & 0x1f);
            match count {
                0 | 0x1fff => Some(0.0),
                1..=20 => None,
                _ => Some(1_350_000.0 / f64::from(count)),
            }
        }
        Layout::Ite { .. } => None,
    }
}
