use crate::channel::{Channel, ChannelId, Prominence};
use crate::ring::byte_cursor::{ByteCursor, ByteSink};
use crate::source::{SourceReport, SourceState};
use crate::unit::Unit;

const CATALOG_VERSION: u16 = 1;

/// The channels and sources of a session, which the ring keeps so a reader can name each value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    /// Every channel the session records.
    pub channels: Vec<Channel>,
    /// What each source found when the session started.
    pub sources: Vec<SourceReport>,
}

impl Catalog {
    /// The channel with `id`, if the catalog lists it.
    #[must_use]
    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|channel| channel.id == id)
    }

    /// The catalog's bytes in the ring.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut sink = ByteSink::default();
        sink.u16(CATALOG_VERSION);
        sink.u16(u16::try_from(self.channels.len()).unwrap_or(u16::MAX));
        for channel in self.channels.iter().take(usize::from(u16::MAX)) {
            sink.u32(channel.id.raw());
            sink.u8(channel.unit.code());
            sink.u8(match channel.prominence {
                Prominence::Summary => 1,
                Prominence::Detail => 2,
            });
            sink.short_string(&channel.key);
            sink.short_string(&channel.source);
        }
        sink.u16(u16::try_from(self.sources.len()).unwrap_or(u16::MAX));
        for source in self.sources.iter().take(usize::from(u16::MAX)) {
            sink.short_string(&source.name);
            let (state, channels, reason) = match &source.state {
                SourceState::Available { channels } => (1, *channels, ""),
                SourceState::Absent { reason } => (2, 0, reason.as_str()),
                SourceState::Failed { reason } => (3, 0, reason.as_str()),
            };
            sink.u8(state);
            sink.u16(channels);
            sink.long_string(reason);
            sink.long_string(&source.detail);
        }
        sink.into_bytes()
    }

    /// The catalog in `bytes`, or `None` when they don't hold one this version wrote.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut cursor = ByteCursor::new(bytes);
        if cursor.u16()? != CATALOG_VERSION {
            return None;
        }
        let channel_count = cursor.u16()?;
        let mut channels = Vec::with_capacity(usize::from(channel_count));
        for _ in 0..channel_count {
            let id = ChannelId::from_raw(cursor.u32()?);
            let unit = Unit::from_code(cursor.u8()?)?;
            let prominence = match cursor.u8()? {
                1 => Prominence::Summary,
                2 => Prominence::Detail,
                _ => return None,
            };
            let key = cursor.short_string()?;
            let source = cursor.short_string()?;
            channels.push(Channel {
                id,
                key,
                unit,
                source,
                prominence,
            });
        }
        let source_count = cursor.u16()?;
        let mut sources = Vec::with_capacity(usize::from(source_count));
        for _ in 0..source_count {
            let name = cursor.short_string()?;
            let state = cursor.u8()?;
            let channel_count = cursor.u16()?;
            let reason = cursor.long_string()?;
            let detail = cursor.long_string()?;
            let state = match state {
                1 => SourceState::Available {
                    channels: channel_count,
                },
                2 => SourceState::Absent { reason },
                3 => SourceState::Failed { reason },
                _ => return None,
            };
            sources.push(SourceReport {
                name,
                state,
                detail,
            });
        }
        (cursor.position() == bytes.len()).then_some(Self { channels, sources })
    }
}

#[cfg(test)]
mod tests {
    use super::Catalog;
    use crate::channel::{Channel, Prominence};
    use crate::source::{SourceReport, SourceState};
    use crate::unit::Unit;

    fn catalog() -> Catalog {
        Catalog {
            channels: vec![
                Channel::new("cpu.package.power", Unit::Watts, "pdh", Prominence::Summary),
                Channel::new(
                    "gpu0.clock_reasons",
                    Unit::Flags,
                    "nvml",
                    Prominence::Detail,
                ),
            ],
            sources: vec![
                SourceReport {
                    name: "pdh".to_owned(),
                    state: SourceState::Available { channels: 1 },
                    detail: String::new(),
                },
                SourceReport {
                    name: "nvml".to_owned(),
                    state: SourceState::Absent {
                        reason: "nvml.dll isn't installed".to_owned(),
                    },
                    detail: "no NVIDIA driver".to_owned(),
                },
                SourceReport {
                    name: "nvme".to_owned(),
                    state: SourceState::Failed {
                        reason: "access denied".to_owned(),
                    },
                    detail: String::new(),
                },
            ],
        }
    }

    #[test]
    fn a_catalog_round_trips() {
        let catalog = catalog();
        assert_eq!(
            Catalog::decode(&catalog.encode()),
            Some(catalog),
            "channels and sources"
        );
    }

    #[test]
    fn trailing_or_missing_bytes_fail() {
        let mut bytes = catalog().encode();
        bytes.push(0);
        assert_eq!(Catalog::decode(&bytes), None, "a byte too many");
        bytes.truncate(bytes.len() - 2);
        assert_eq!(Catalog::decode(&bytes), None, "a byte too few");
    }

    #[test]
    fn channels_are_found_by_id() {
        let catalog = catalog();
        let id = catalog.channels[1].id;
        assert_eq!(
            catalog.channel(id).map(|channel| channel.key.as_str()),
            Some("gpu0.clock_reasons"),
            "the second channel"
        );
    }
}
