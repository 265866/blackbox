use std::error::Error;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use blackbox_core::{
    COMMIT_PERIOD, DEFAULT_RING_BLOCKS, FAST_PERIOD, RecordSummary, Recorder, RecorderTickers,
    SLOW_PERIOD, SystemClock,
};
use blackbox_win::{OpenedSources, RingFile, ServiceExit, StopEvent};

use crate::data_location::{DataLocation, DataUse};
use crate::logging;

/// `blackbox run`: records in the foreground until Ctrl+C, or for `duration`.
pub(crate) fn run(
    data_dir: Option<PathBuf>,
    duration: Option<Duration>,
) -> Result<(), Box<dyn Error>> {
    logging::to_stderr();
    let location = DataLocation::resolve(data_dir, DataUse::Record)?;
    let stop = StopEvent::try_new()?;
    blackbox_win::stop_on_console_events(&stop)?;
    let timer_stop = stop.try_clone()?;
    if let Some(duration) = duration {
        thread::spawn(move || {
            if !timer_stop.wait_timeout(duration)
                && let Err(error) = timer_stop.signal()
            {
                tracing::error!(%error, "the duration couldn't stop the recorder");
            }
        });
    }
    tracing::info!(
        version = blackbox_core::version_line(),
        ring = %location.ring().display(),
        "recording; press Ctrl+C to stop"
    );
    let summary = record(&location, &stop)?;
    log_summary(&summary);
    Ok(())
}

/// The service's work: records into `%ProgramData%\blackbox` until the service is stopped,
/// logging to `blackbox.log` there.
pub(crate) fn serve(stop: &StopEvent) -> ServiceExit {
    let Ok(location) = DataLocation::for_service() else {
        return ServiceExit::Failure;
    };
    if logging::to_file(&location.log()).is_err() {
        return ServiceExit::Failure;
    }
    tracing::info!(
        version = blackbox_core::version_line(),
        ring = %location.ring().display(),
        "service recording"
    );
    match record(&location, stop) {
        Ok(summary) => {
            log_summary(&summary);
            ServiceExit::Success
        }
        Err(error) => {
            tracing::error!(%error, "the service stopped recording");
            ServiceExit::Failure
        }
    }
}

/// Opens the ring and every source, and records until `stop` is signaled. `run` and the
/// service share it.
fn record(location: &DataLocation, stop: &StopEvent) -> Result<RecordSummary, Box<dyn Error>> {
    let ring = RingFile::open_for_recording(&location.ring(), DEFAULT_RING_BLOCKS)?;
    let opened = OpenedSources::open();
    let recorder = Recorder::try_new(opened.sources, opened.reports, SystemClock::start())?;
    let tickers = RecorderTickers {
        fast: stop.ticker(FAST_PERIOD)?,
        slow: stop.ticker(SLOW_PERIOD)?,
        commit: stop.ticker(COMMIT_PERIOD)?,
    };
    Ok(recorder.run(ring, tickers)?)
}

fn log_summary(summary: &RecordSummary) {
    let millis =
        |quantile: Option<Duration>| quantile.map_or(0.0, |value| value.as_secs_f64() * 1000.0);
    tracing::info!(
        session = summary.session.session,
        frames = summary.frames,
        commits = summary.commits,
        failed_commits = summary.failed_commits,
        dropped_samples = summary.dropped_samples,
        commit_p50_ms = format!("{:.3}", millis(summary.commit_latency.quantile(500))),
        commit_p99_ms = format!("{:.3}", millis(summary.commit_latency.quantile(990))),
        commit_max_ms = format!("{:.3}", millis(Some(summary.commit_latency.max()))),
        "stopped cleanly"
    );
}
