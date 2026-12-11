use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::{self, Builder, JoinHandle};
use std::time::{Duration, Instant};

use blackbox_core::dumps::{AnalysisResult, ArchiveLimits, ArchivePass, ArchiveScan, ScanProblem};
use blackbox_core::incidents::{Store, StoreAccess};
use blackbox_core::{Clock as _, SystemClock};
use blackbox_win::{Debugger, FileAccess, StopEvent};

use crate::analyzing::{self, SYMBOLS_DIR};

/// The archive's folder name in the data directory.
const ARCHIVE_DIR: &str = "archive";

/// How long the debugger may take on one dump.
const ANALYSIS_TIMEOUT: Duration = Duration::from_mins(5);

/// How often the archive looks again without a wake: Windows Error Reporting moves reports from
/// its queue to its archive, and a dump can appear without an event the capture keeps.
const RESCAN: Duration = Duration::from_mins(30);

/// How often a wait checks the stop event.
const STOP_POLL: Duration = Duration::from_millis(250);

/// How many unreadable paths a pass names in its log line.
const NAMED_PROBLEMS: usize = 8;

/// How long the recorder waits for the archive thread after it stops.
const JOIN_DEADLINE: Duration = Duration::from_secs(1);

/// What the archive thread starts from.
#[derive(Debug)]
pub(crate) struct ArchiveStart {
    /// The incident database.
    pub(crate) database: PathBuf,
    /// The data directory, which holds the archive and the symbol cache.
    pub(crate) data_dir: PathBuf,
    /// Who may change the data directory's files.
    pub(crate) access: FileAccess,
    /// Woken by the capture thread once the database is ready, and when an event about a dump
    /// or a kernel report arrives.
    pub(crate) wake: Receiver<()>,
    /// The recorder's stop event.
    pub(crate) stop: StopEvent,
}

/// Starts the archive thread. It copies new dumps and kernel error reports into the archive and
/// analyzes each dump, in background mode, and shares nothing with the sampling and ring writes
/// but the stop event: the debugger runs in a child process at below-normal priority.
pub(crate) fn spawn(start: ArchiveStart) -> Result<JoinHandle<()>, Box<dyn Error>> {
    Ok(Builder::new()
        .name("blackbox archive".to_owned())
        .spawn(move || {
            if let Err(error) = blackbox_win::enter_background_mode() {
                tracing::warn!(%error, "the archive thread runs at normal priority");
            }
            if let Err(error) = run(&start) {
                tracing::error!(%error, "the crash archive is off; the recorder keeps recording");
            }
        })?)
}

/// Waits up to [`JOIN_DEADLINE`] for the archive thread, and leaves it behind otherwise, as when
/// it is copying a large file.
pub(crate) fn join(handle: JoinHandle<()>) {
    let end = Instant::now() + JOIN_DEADLINE;
    while !handle.is_finished() && Instant::now() < end {
        thread::sleep(Duration::from_millis(20));
    }
    if handle.is_finished() {
        if handle.join().is_err() {
            tracing::error!("the archive thread panicked");
        }
    } else {
        tracing::warn!("the archive thread is still working at the stop; leaving it behind");
    }
}

fn run(start: &ArchiveStart) -> Result<(), Box<dyn Error>> {
    if !wait_for_wake(start, None) {
        return Ok(());
    }
    let archive = start.data_dir.join(ARCHIVE_DIR);
    match start.access {
        FileAccess::Protected => blackbox_win::prepare_private_dir(&archive)?,
        FileAccess::AsCreated => fs::create_dir_all(&archive)
            .map_err(|error| format!("creating {} failed: {error}", archive.display()))?,
    }
    let symbols = start.data_dir.join(SYMBOLS_DIR);
    fs::create_dir_all(&symbols)
        .map_err(|error| format!("creating {} failed: {error}", symbols.display()))?;
    let mut store = Store::open(&start.database, StoreAccess::Write)?;
    let debugger = Debugger::find();
    if let Some(debugger) = &debugger {
        tracing::info!(debugger = %debugger.path().display(), "dumps are analyzed");
    } else {
        tracing::info!(
            "no debugger found, so dumps are archived but not analyzed; install WinDbg to have \
             them analyzed"
        );
    }
    let clock = SystemClock::start();
    loop {
        archive_once(&mut store, &archive, start, &clock);
        if let Some(debugger) = &debugger {
            analyze_pending(&mut store, debugger, &archive, &symbols, start, &clock);
        }
        if !wait_for_wake(start, Some(RESCAN)) {
            return Ok(());
        }
    }
}

/// Waits for a wake, up to `timeout` when one is given, and returns whether to go on: false
/// once the recorder stops or the capture thread is gone before its first wake.
fn wait_for_wake(start: &ArchiveStart, timeout: Option<Duration>) -> bool {
    let end = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        if start.stop.wait_timeout(Duration::ZERO) {
            return false;
        }
        match start.wake.recv_timeout(STOP_POLL) {
            Ok(()) => {
                while start.wake.try_recv().is_ok() {}
                return true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if timeout.is_none() {
                    return false;
                }
                if start.stop.wait_timeout(STOP_POLL) {
                    return false;
                }
            }
        }
        if end.is_some_and(|end| Instant::now() >= end) {
            return true;
        }
    }
}

/// One pass: finds what Windows keeps, copies what is new, links it, and logs what couldn't be
/// read, such as the folders only administrators may read when the recorder isn't elevated.
fn archive_once(store: &mut Store, archive: &Path, start: &ArchiveStart, clock: &SystemClock) {
    let sources = match blackbox_win::crash_evidence_sources() {
        Ok(sources) => sources,
        Err(error) => {
            tracing::warn!(%error, "Windows' crash evidence folders couldn't be found");
            return;
        }
    };
    let trusted = |path: &Path| -> Result<bool, String> {
        blackbox_win::has_trusted_owner(path).map_err(|error| error.to_string())
    };
    let scan = ArchiveScan::of(&sources, &trusted);
    let stop = || start.stop.wait_timeout(Duration::ZERO);
    let pass = match ArchivePass::run(
        store,
        archive,
        &scan.candidates,
        ArchiveLimits::default(),
        clock.utc(),
        &stop,
    ) {
        Ok(pass) => pass,
        Err(error) => {
            tracing::warn!(%error, "the crash archive pass failed; trying again at the next wake");
            return;
        }
    };
    if !scan.untrusted.is_empty() {
        tracing::warn!(
            count = scan.untrusted.len(),
            first = %scan.untrusted[0].display(),
            "error report folders or files not owned by SYSTEM or Administrators were left out"
        );
    }
    let problems: Vec<&ScanProblem> = scan.problems.iter().chain(&pass.failures).collect();
    if !problems.is_empty() {
        let named: Vec<String> = problems
            .iter()
            .take(NAMED_PROBLEMS)
            .map(|problem| format!("{} ({})", problem.path.display(), problem.error))
            .collect();
        let more = problems.len().saturating_sub(NAMED_PROBLEMS);
        tracing::warn!(
            count = problems.len(),
            paths = %named.join("; "),
            more,
            "crash evidence couldn't be read; reading Windows' dump and error report folders \
             needs an elevated recorder, such as the service"
        );
    }
    tracing::info!(
        found = scan.candidates.len(),
        copied = pass.copied.len(),
        recorded = pass.recorded.len(),
        duplicates = pass.duplicates,
        unchanged = pass.unchanged,
        linked = pass.linked,
        evicted = pass.evicted.len(),
        unreadable = problems.len(),
        "crash archive pass"
    );
}

/// Runs the debugger on each copied dump not analyzed yet, one at a time, until the recorder
/// stops.
fn analyze_pending(
    store: &mut Store,
    debugger: &Debugger,
    archive: &Path,
    symbols: &Path,
    start: &ArchiveStart,
    clock: &SystemClock,
) {
    let pending = match store.pending_analyses() {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(%error, "dumps to analyze couldn't be listed");
            return;
        }
    };
    let stop = || start.stop.wait_timeout(Duration::ZERO);
    for dump in pending {
        if stop() {
            return;
        }
        let path = archive.join(&dump.stored);
        let started = Instant::now();
        let result = analyzing::run(debugger, &path, symbols, ANALYSIS_TIMEOUT, &stop);
        if stop() {
            return;
        }
        match &result {
            AnalysisResult::Analyzed(analysis) => tracing::info!(
                dump = %path.display(),
                bucket = analysis.failure_bucket.as_deref().unwrap_or("none"),
                seconds = started.elapsed().as_secs(),
                "dump analyzed"
            ),
            AnalysisResult::Failed(reason) => tracing::warn!(
                dump = %path.display(),
                reason,
                "dump analysis failed"
            ),
        }
        let name = debugger.path().display().to_string();
        if let Err(error) = store.save_analysis(dump.file, &name, &result, clock.utc()) {
            tracing::warn!(%error, "a dump analysis couldn't be saved");
        }
    }
}
