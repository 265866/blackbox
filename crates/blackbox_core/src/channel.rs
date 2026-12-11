use std::fmt::{self, Display, Formatter};

use crate::unit::Unit;

/// A channel's stable identity: the 32-bit FNV-1a hash of its key.
///
/// The same sensor gets the same id in every session and every build, so frames written by an
/// older session still name the right channel when a newer session's catalog lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelId(u32);

impl ChannelId {
    /// The id of the channel with `key`.
    #[must_use]
    pub fn of_key(key: &str) -> Self {
        let mut hash: u32 = 0x81_1c_9d_c5;
        for byte in key.bytes() {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x01_00_01_93);
        }
        Self(hash)
    }

    /// The id stored as `raw` in the ring.
    #[must_use]
    pub fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The id as the ring stores it.
    #[must_use]
    pub fn raw(self) -> u32 {
        self.0
    }
}

impl Display for ChannelId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "#{:08x}", self.0)
    }
}

/// Whether `blackbox tail` shows a channel by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prominence {
    /// One of the few channels that summarize the machine, shown by default.
    Summary,
    /// Shown when asked for by name or with every channel.
    Detail,
}

/// One value a source measures, such as the CPU package power.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// The stable identity derived from `key`.
    pub id: ChannelId,
    /// The dotted name, such as `cpu.package.power`.
    pub key: String,
    /// What the values measure.
    pub unit: Unit,
    /// The name of the source that reads it, such as `pdh`.
    pub source: String,
    /// Whether `blackbox tail` shows it by default.
    pub prominence: Prominence,
}

impl Channel {
    /// A channel named `key`, read by `source`.
    #[must_use]
    pub fn new(key: &str, unit: Unit, source: &str, prominence: Prominence) -> Self {
        Self {
            id: ChannelId::of_key(key),
            key: key.to_owned(),
            unit,
            source: source.to_owned(),
            prominence,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelId;

    #[test]
    fn ids_follow_the_fnv_1a_reference_values() {
        assert_eq!(ChannelId::of_key("").raw(), 0x81_1c_9d_c5, "empty input");
        assert_eq!(ChannelId::of_key("a").raw(), 0xe4_0c_29_2c, "one letter");
        assert_eq!(ChannelId::of_key("foobar").raw(), 0xbf_9c_f9_68, "a word");
    }

    #[test]
    fn different_keys_get_different_ids() {
        assert_ne!(
            ChannelId::of_key("cpu.package.power"),
            ChannelId::of_key("cpu.cores.power"),
            "two channels of one source"
        );
    }
}
