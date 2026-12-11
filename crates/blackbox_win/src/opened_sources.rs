use blackbox_core::{BoardSetting, Prominence, Settings, Source, SourceReport, SourceState};

use crate::adl_source::AdlSource;
use crate::d3dkmt_source::D3dkmtSource;
use crate::hwinfo_source::HwinfoSource;
use crate::igcl_source::IgclSource;
use crate::nvme_source::NvmeSource;
use crate::nvml_source::{NvmlLane, NvmlSource};
use crate::pawnio_source::PawnioSource;
use crate::pdh_source::PdhSource;

/// Every source that found something to read on this machine, and a report from each, found
/// or not.
#[derive(Debug, Default)]
pub struct OpenedSources {
    /// The sources to record.
    pub sources: Vec<Box<dyn Source>>,
    /// What each source found.
    pub reports: Vec<SourceReport>,
}

impl OpenedSources {
    /// Opens ordinary sensors first. A missing or failed source leaves a report.
    #[must_use]
    pub fn open(settings: Result<Settings, String>) -> Self {
        let mut opened = Self::default();
        PdhSource::open().collect_into(&mut opened.sources, &mut opened.reports);
        let nvml = NvmlSource::open(NvmlLane::Fast);
        let adl = AdlSource::open();
        let igcl = IgclSource::open();
        let adapter_prominence =
            if nvml.source.is_some() || adl.source.is_some() || igcl.source.is_some() {
                Prominence::Detail
            } else {
                Prominence::Summary
            };
        nvml.collect_into(&mut opened.sources, &mut opened.reports);
        NvmlSource::open(NvmlLane::Slow).collect_into(&mut opened.sources, &mut opened.reports);
        adl.collect_into(&mut opened.sources, &mut opened.reports);
        igcl.collect_into(&mut opened.sources, &mut opened.reports);
        D3dkmtSource::open(adapter_prominence)
            .collect_into(&mut opened.sources, &mut opened.reports);
        NvmeSource::open().collect_into(&mut opened.sources, &mut opened.reports);
        let board = settings.as_ref().ok().copied();
        for source in PawnioSource::open(settings.map(|s| s.pawnio)) {
            source.collect_into(&mut opened.sources, &mut opened.reports);
        }
        if let Some(settings) = board {
            opened.add_board(settings);
        }
        opened
    }

    /// Probes only the motherboard providers, using the same settings as the recorder.
    #[must_use]
    pub fn board(settings: Settings) -> Self {
        let mut opened = Self::default();
        opened.add_board(settings);
        opened
    }

    fn add_board(&mut self, settings: Settings) {
        if settings.board == BoardSetting::Off {
            self.reports.push(SourceReport {
                name: "board".to_owned(),
                state: SourceState::Absent {
                    reason: "turned off by `board = off` in blackbox.conf".to_owned(),
                },
                detail: String::new(),
            });
            return;
        }
        if settings.board != BoardSetting::Hwinfo {
            for source in PawnioSource::board(Ok(settings.pawnio)) {
                source.collect_into(&mut self.sources, &mut self.reports);
            }
        }
        if settings.board != BoardSetting::Pawnio {
            HwinfoSource::open().collect_into(&mut self.sources, &mut self.reports);
        }
    }
}

#[cfg(test)]
mod tests {
    use blackbox_core::{BoardSetting, PawnioSetting, Settings, SourceState};

    use super::OpenedSources;

    #[test]
    fn a_board_preference_cannot_override_the_driver_opt_out() {
        for board in [BoardSetting::Off, BoardSetting::Pawnio] {
            let opened = OpenedSources::board(Settings {
                board,
                pawnio: PawnioSetting::Off,
            });
            assert!(opened.sources.is_empty());
            assert_eq!(opened.reports.len(), 1);
            let SourceState::Absent { reason } = &opened.reports[0].state else {
                panic!("neither provider should be opened")
            };
            assert!(reason.contains(if board == BoardSetting::Off {
                "board = off"
            } else {
                "pawnio = off"
            }));
        }
    }
}
