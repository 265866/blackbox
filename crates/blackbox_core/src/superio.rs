//! Super I/O motherboard sensors. A chip determines the register encoding. The
//! baseboard determines which external voltage dividers and headers are known.
//!
//! The caller verifies the chip and serializes register access. These decoders
//! only request reads. They never enable a sensor, change a divider, or set a fan.

mod chip;
mod enabled;
mod sensors;
mod wiring;

pub use chip::{Chip, Family};
pub use sensors::Sensors;

#[cfg(test)]
mod tests;
