/// How the service's work ended, for the exit code it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceExit {
    /// It stopped cleanly.
    Success,
    /// It failed; the service control manager restarts it.
    Failure,
}
