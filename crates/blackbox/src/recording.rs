use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use blackbox_core::{DEFAULT_RING_BLOCKS, RecordSummary, Recorder, RingSnapshot, SystemClock};
use blackbox_win::{OpenedSources, RingFile, ServiceExit, StopEvent};

use crate::archiving::{self, ArchiveStart};
use crate::capture::{self, CaptureStart, PreviousRecording};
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
    let start_timer = move || {
        if let Some(duration) = duration {
            thread::spawn(move || {
                if !timer_stop.wait_timeout(duration)
                    && let Err(error) = timer_stop.signal()
                {
                    tracing::error!(%error, "the duration couldn't stop the recorder");
                }
            });
        }
    };
    tracing::info!(
        version = blackbox_core::version_line(),
        ring = %location.ring().display(),
        "recording; press Ctrl+C to stop"
    );
    let summary = record(&location, &stop, start_timer)?;
    log_summary(&summary);
    Ok(())
}

/// The service's work: records into `%ProgramData%\blackbox` until the service is stopped,
/// logging to `blackbox.log` there. A failure it can't put in that log, such as a data
/// directory it can't secure, goes to the Windows Application log.
pub(crate) fn serve(stop: &StopEvent) -> ServiceExit {
    let location = match DataLocation::for_service() {
        Ok(location) => location,
        Err(error) => {
            report(&format!(
                "the service can't use its data directory: {error}"
            ));
            return ServiceExit::Failure;
        }
    };
    if let Err(error) = logging::to_file(&location.log(), location.file_access()) {
        report(&format!(
            "the service can't open its log {}, so it records without one: {error}",
            location.log().display()
        ));
    }
    tracing::info!(
        version = blackbox_core::version_line(),
        ring = %location.ring().display(),
        "service recording"
    );
    match record(&location, stop, || {}) {
        Ok(summary) => {
            log_summary(&summary);
            ServiceExit::Success
        }
        Err(error) => {
            tracing::error!(%error, "the service stopped recording");
            report(&format!("the service stopped recording: {error}"));
            ServiceExit::Failure
        }
    }
}

/// Writes `message` to the Windows Application log, which works before the service's own log
/// is open.
fn report(message: &str) {
    if let Err(error) = blackbox_win::report_to_event_log(message) {
        tracing::error!(%error, message, "the event log refused a message");
    }
}

/// Opens the ring and every source, starts the event capture, calls `started`, and records
/// until `stop` is signaled. `run` and the service share it. Opening the sources can take
/// seconds, so `run` starts its `--duration` timer in `started` rather than before.
///
/// The capture runs on a thread of its own, started after the ring has been read for how the
/// previous session ended. A capture that can't start is logged and the recording goes on.
fn record(
    location: &DataLocation,
    stop: &StopEvent,
    started: impl FnOnce(),
) -> Result<RecordSummary, Box<dyn Error>> {
    let mut ring = RingFile::open_for_recording(
        &location.ring(),
        DEFAULT_RING_BLOCKS,
        location.file_access(),
    )?;
    let previous = match RingSnapshot::read(&mut ring) {
        Ok(snapshot) => PreviousRecording::from_ring(&snapshot),
        Err(error) => {
            tracing::warn!(%error, "the ring couldn't be read for how the last session ended");
            PreviousRecording::default()
        }
    };
    let (archive_wake, wake) = mpsc::channel();
    let capture = capture::spawn(CaptureStart {
        database: location.database(),
        access: location.file_access(),
        ring: location.ring(),
        previous,
        stop: stop.try_clone()?,
        archive_wake: Some(archive_wake),
    });
    let capture = match capture {
        Ok(handle) => Some(handle),
        Err(error) => {
            tracing::error!(%error, "the capture thread couldn't start; recording without it");
            None
        }
    };
    let archive = archiving::spawn(ArchiveStart {
        database: location.database(),
        data_dir: location.dir().to_owned(),
        access: location.file_access(),
        wake,
        stop: stop.try_clone()?,
    });
    let archive = match archive {
        Ok(handle) => Some(handle),
        Err(error) => {
            tracing::error!(%error, "the archive thread couldn't start; recording without it");
            None
        }
    };
    let opened = OpenedSources::open(location.pawnio_setting());
    let recorder = Recorder::new(opened.sources, opened.reports, SystemClock::start());
    started();
    let summary = recorder.run(ring, |ticker| stop.ticker(ticker.period()));
    if let Some(handle) = capture {
        if summary.is_err()
            && let Err(error) = stop.signal()
        {
            tracing::error!(%error, "the capture thread couldn't be told to stop");
        }
        capture::join(handle);
    }
    if let Some(handle) = archive {
        archiving::join(handle);
    }
    Ok(summary?)
}

fn log_summary(summary: &RecordSummary) {
    tracing::info!(
        session = summary.session.session,
        frames = summary.frames,
        commits = summary.commits,
        failed_commits = summary.failed_commits,
        dropped_samples = summary.dropped_samples,
        commit_max_ms = format!("{:.3}", summary.max_commit_latency.as_secs_f64() * 1000.0),
        abandoned_sources = summary.abandoned_sources.join(", "),
        "stopped cleanly"
    );
}
