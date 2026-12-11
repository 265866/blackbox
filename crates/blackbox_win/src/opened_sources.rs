use blackbox_core::{Prominence, Source, SourceReport};

use crate::adl_source::AdlSource;
use crate::d3dkmt_source::D3dkmtSource;
use crate::igcl_source::IgclSource;
use crate::nvme_source::NvmeSource;
use crate::nvml_source::{NvmlLane, NvmlSource};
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
    /// Opens every driverless source. None of them needs elevation, and a source that is
    /// absent or fails leaves a report instead.
    #[must_use]
    pub fn open() -> Self {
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
        opened
    }
}
