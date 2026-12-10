use blackbox_core::{Source, SourceReport};

/// What opening a source gave: the source, if it has anything to read here, and its report.
#[derive(Debug)]
pub struct OpenedSource<S> {
    /// The source, or `None` when it is absent or failed.
    pub source: Option<S>,
    /// What it found, for the log and `blackbox status`.
    pub report: SourceReport,
}

impl<S: Source + 'static> OpenedSource<S> {
    /// Moves the source, if any, into `sources` and the report into `reports`.
    pub fn collect_into(self, sources: &mut Vec<Box<dyn Source>>, reports: &mut Vec<SourceReport>) {
        if let Some(source) = self.source {
            sources.push(Box::new(source));
        }
        reports.push(self.report);
    }
}
