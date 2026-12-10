use std::fmt::{self, Debug, Formatter};

use blackbox_core::{Prominence, Source, SourceReport};

use crate::d3dkmt_source::D3dkmtSource;
use crate::nvme_source::NvmeSource;
use crate::nvml_source::{NvmlLane, NvmlSource};
use crate::pdh_source::{PdhLane, PdhSource};

/// Every source that found something to read on this machine, and a report from each, found
/// or not.
#[derive(Default)]
pub struct OpenedSources {
    /// The sources to record.
    pub sources: Vec<Box<dyn Source>>,
    /// What each source found.
    pub reports: Vec<SourceReport>,
}

impl Debug for OpenedSources {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.sources.iter().map(|source| source.name()).collect();
        f.debug_struct("OpenedSources")
            .field("sources", &names)
            .field("reports", &self.reports)
            .finish()
    }
}

impl OpenedSources {
    /// Opens every driverless source. None of them needs elevation, and a source that is
    /// absent or fails leaves a report instead.
    #[must_use]
    pub fn open() -> Self {
        let mut opened = Self::default();
        PdhSource::open(PdhLane::Fast).collect_into(&mut opened.sources, &mut opened.reports);
        PdhSource::open(PdhLane::Slow).collect_into(&mut opened.sources, &mut opened.reports);
        let nvml = NvmlSource::open(NvmlLane::Fast);
        let adapter_prominence = if nvml.source.is_some() {
            Prominence::Detail
        } else {
            Prominence::Summary
        };
        nvml.collect_into(&mut opened.sources, &mut opened.reports);
        NvmlSource::open(NvmlLane::Slow).collect_into(&mut opened.sources, &mut opened.reports);
        D3dkmtSource::open(adapter_prominence)
            .collect_into(&mut opened.sources, &mut opened.reports);
        NvmeSource::open().collect_into(&mut opened.sources, &mut opened.reports);
        opened
    }
}
