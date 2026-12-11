use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::{self, Builder, JoinHandle};
use std::time::{Duration, Instant};

use blackbox_core::dumps::{AnalysisResult, ArchiveLimits, ArchivePass, ArchiveScan, ScanProblem};
use blackbox_core::incidents::{Store, StoreAccess};
use blackbox_core::{Clock as _, SystemClock, UtcMicros};
use blackbox_win::{Debugger, Elevation, FileAccess, StopEvent};

use crate::analyzing::{self, SYMBOLS_DIR};

/// The archive's folder name in the data directory.
const ARCHIVE_DIR: &str = "archive";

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

/// Archives and analyzes dumps on each wake until the recorder stops. The debugger is looked up
/// on each pass, since a `WinDbg` update removes the folder of the version it replaces.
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
    let clock = SystemClock::start();
    let mut logged: Option<Option<PathBuf>> = None;
    loop {
        archive_once(&mut store, &archive, start, &clock);
        let debugger = Debugger::find();
        let path = debugger
            .as_ref()
            .map(|debugger| debugger.path().to_path_buf());
        if logged.as_ref() != Some(&path) {
            if let Some(path) = &path {
                tracing::info!(debugger = %path.display(), "dumps are analyzed");
            } else {
                tracing::info!(
                    "no debugger found, so dumps are archived but not analyzed; install WinDbg \
                     to have them analyzed"
                );
            }
            logged = Some(path);
        }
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
        let paths = named.join("; ");
        let warning = unreadable_warning(Elevation::current().ok());
        tracing::warn!(count = problems.len(), %paths, more, "{warning}");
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

fn unreadable_warning(elevation: Option<Elevation>) -> &'static str {
    match elevation {
        Some(Elevation::Limited) => {
            "crash evidence couldn't be read; reading Windows' dump and error report \
             folders needs an elevated recorder, such as the service"
        }
        Some(Elevation::Elevated) | None => {
            "crash evidence couldn't be read, such as a file Windows was still writing; \
             the next pass tries again"
        }
    }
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
        let result = analyzing::run(debugger, &path, symbols, &stop);
        if stop() {
            return;
        }
        match &result {
            Ok(AnalysisResult::Analyzed(analysis)) => tracing::info!(
                dump = %path.display(),
                bucket = analysis.failure_bucket.as_deref().unwrap_or("none"),
                seconds = started.elapsed().as_secs(),
                "dump analyzed"
            ),
            Ok(AnalysisResult::Failed(reason)) => tracing::warn!(
                dump = %path.display(),
                reason,
                "dump analysis failed"
            ),
            Err(reason) => tracing::warn!(
                dump = %path.display(),
                reason,
                "dump analysis put off to the next pass"
            ),
        }
        let name = debugger.path().display().to_string();
        save(store, dump.file, &name, result, clock.utc());
    }
}

/// Saves what `debugger` found in the dump of `file`, unless `result` is an error, which may go
/// away, so that the next pass runs the dump again.
fn save(
    store: &mut Store,
    file: i64,
    debugger: &str,
    result: Result<AnalysisResult, String>,
    now: UtcMicros,
) {
    if let Ok(result) = result
        && let Err(error) = store.save_analysis(file, debugger, &result, now)
    {
        tracing::warn!(%error, "a dump analysis couldn't be saved");
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use blackbox_core::UtcMicros;
    use blackbox_core::dumps::{AnalysisResult, ArchiveKind, NewArchivedFile};
    use blackbox_core::incidents::{Store, StoreAccess};
    use blackbox_win::Elevation;

    #[test]
    fn only_a_known_limited_token_gets_the_elevation_hint() {
        assert!(super::unreadable_warning(Some(Elevation::Limited)).contains("elevated recorder"));
        let retry = super::unreadable_warning(Some(Elevation::Elevated));
        assert!(retry.contains("the next pass tries again"));
        assert_eq!(super::unreadable_warning(None), retry);
    }

    #[test]
    fn a_result_that_may_go_away_isnt_saved_and_the_dump_is_offered_again() {
        let dir = env::temp_dir().join(format!("blackbox-archiving-save-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        fs::create_dir(&dir).expect("a test directory");
        let now = UtcMicros::parse_utc("2026-12-01T13:00:00Z").expect("a valid time");
        let mut store = Store::open(&dir.join("blackbox.db"), StoreAccess::Write).expect("opens");
        let file = store
            .record_archived(
                &NewArchivedFile {
                    kind: ArchiveKind::Minidump,
                    source: r"C:\Windows\Minidump\120126-1-01.dmp".to_owned(),
                    stored: Some(r"Minidump\120126-1-01.dmp".to_owned()),
                    size: 10,
                    modified: now,
                    hash: "00".repeat(32),
                    hashed_bytes: None,
                    note: None,
                },
                now,
            )
            .expect("stores")
            .id();
        super::save(
            &mut store,
            file,
            "cdb.exe",
            Err("the debugger was still running after 300 s and was stopped".to_owned()),
            now,
        );
        assert_eq!(
            store.pending_analyses().expect("lists").len(),
            1,
            "a timeout isn't stored, so the next pass offers the dump again"
        );
        super::save(
            &mut store,
            file,
            "cdb.exe",
            Ok(AnalysisResult::Failed(
                "Could not open dump file".to_owned(),
            )),
            now,
        );
        assert!(
            store.pending_analyses().expect("lists").is_empty(),
            "an unreadable dump is stored as failed"
        );
        drop(store);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}
