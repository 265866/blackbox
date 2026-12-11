use std::env;
use std::io::{self, BufReader};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::Builder;
use std::time::{Duration, Instant};

use blackbox_core::doctor::PawnioState;
use blackbox_core::pawnio::{
    Handshake, HandshakeReader, Lane, PlannedChannel, WorkerLine, WorkerRequest,
};
use blackbox_core::{
    Channel, PawnioSetting, ReadCost, SETTINGS_FILE, Source, SourceCadence, SourceError,
    SourceReport, SourceState,
};
use windows_sys::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

use crate::kill_on_close_job::KillOnCloseJob;
use crate::opened_source::OpenedSource;
use crate::pawnio_module::{DeviceState, PawnioModule};

/// Separate processes keep the CPU and motherboard timeouts independent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerKind {
    Cpu,
    Board,
}

impl WorkerKind {
    fn command(self) -> &'static str {
        match self {
            Self::Cpu => "pawnio-worker",
            Self::Board => "board-worker",
        }
    }
}

/// The package lane's source: package and CCD temperatures and the limit reasons.
const FAST_SOURCE: &str = "pawnio";

/// The per-core lane's source: each core's temperature and voltage.
const SLOW_SOURCE: &str = "pawnio-cores";

/// What `blackbox status` says when the driver isn't installed.
const INSTALL_HINT: &str = "the PawnIO driver isn't installed. With it blackbox also records \
    per-core CPU temperatures and voltages, the package temperature and the limit reasons on \
    Intel, and Tctl and each CCD's temperature on AMD Zen. Install it with `winget install \
    namazso.PawnIO`, then restart the recorder";

/// How long a new worker has to load its module, probe and list its channels.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a read may take before the worker counts as stuck and is killed. Until then the
/// channels keep their last values and age.
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// The reads timed at open to choose the package lane's cadence.
const COST_READS: usize = 5;

/// The per-core lane's period. Each per-core read moves the worker's thread onto that core,
/// waking it if it sleeps, so these are read once a second, not every 100 ms.
const SLOW_EVERY: NonZeroU32 = NonZeroU32::MIN;

/// Hardware registers read through the `PawnIO` driver in separate worker processes.
///
/// Two sources share one worker: `pawnio` for the package lane and `pawnio-cores` for the
/// per-core lane. The motherboard source has its own worker. Each read is one request and one
/// response line. A
/// worker that doesn't answer within 2 seconds is killed, and the next read after the
/// recorder's backoff starts a new one, unless the killed one is still stuck in the driver.
#[derive(Debug)]
pub struct PawnioSource {
    name: &'static str,
    lane: Lane,
    cadence: SourceCadence,
    channels: Vec<Channel>,
    #[cfg_attr(
        dylint_lib = "trellis_lints",
        expect(
            shared_ownership,
            reason = "the package and per-core sources share one worker process from their own \
                      recorder threads, either of which can outlive the other when its read is \
                      stuck"
        )
    )]
    link: Arc<Mutex<Link>>,
}

impl PawnioSource {
    /// Opens the `PawnIO` sources: none when `setting` is off or unreadable, the driver isn't
    /// installed or the processor has nothing to read, each with a report that says why; one
    /// per lane with channels otherwise.
    #[must_use]
    pub fn open(setting: Result<PawnioSetting, String>) -> Vec<OpenedSource<Self>> {
        Self::start(setting, WorkerKind::Cpu)
    }

    pub(crate) fn board(setting: Result<PawnioSetting, String>) -> Vec<OpenedSource<Self>> {
        Self::start(setting, WorkerKind::Board)
    }

    fn start(setting: Result<PawnioSetting, String>, kind: WorkerKind) -> Vec<OpenedSource<Self>> {
        match open_link(setting, kind) {
            Ok(opened) => opened,
            Err(state) => vec![OpenedSource {
                source: None,
                report: SourceReport {
                    name: if kind == WorkerKind::Board {
                        "board"
                    } else {
                        FAST_SOURCE
                    }
                    .to_owned(),
                    state,
                    detail: String::new(),
                },
            }],
        }
    }
}

fn open_link(
    setting: Result<PawnioSetting, String>,
    kind: WorkerKind,
) -> Result<Vec<OpenedSource<PawnioSource>>, SourceState> {
    let ready = start_first_worker(setting, kind).map_err(|refusal| match (kind, refusal) {
        (WorkerKind::Board, Refusal::NotInstalled) => SourceState::Absent {
            reason:
                "install PawnIO for direct motherboard readings, or enable HWiNFO shared memory"
                    .to_owned(),
        },
        (_, other) => other.source_state(),
    })?;
    let ReadyWorker {
        exe,
        job,
        worker,
        channels,
        detail,
    } = ready;
    let link = Link {
        kind,
        exe,
        job,
        worker: Some(worker),
        left_behind: Vec::new(),
        channels,
    };
    if kind == WorkerKind::Board {
        let channels: Vec<Channel> = link.channels.iter().map(|c| c.channel("board")).collect();
        return Ok(vec![OpenedSource {
            report: SourceReport {
                name: "board".to_owned(),
                state: SourceState::Available {
                    channels: u16::try_from(channels.len()).unwrap_or(u16::MAX),
                },
                detail,
            },
            source: Some(PawnioSource {
                name: "board",
                lane: Lane::Slow,
                cadence: SourceCadence::HalfSecond,
                channels,
                link: Arc::new(Mutex::new(link)),
            }),
        }]);
    }
    sources_of(link, &detail)
}

/// The sources of `link`'s lanes that have channels, the package lane's cadence set by what
/// its first reads cost.
fn sources_of(
    mut link: Link,
    detail: &str,
) -> Result<Vec<OpenedSource<PawnioSource>>, SourceState> {
    let mut reads = Vec::with_capacity(COST_READS);
    for _ in 0..COST_READS {
        let started = Instant::now();
        link.read(Lane::Fast).map_err(|error| SourceState::Failed {
            reason: format!("a first read failed: {error}"),
        })?;
        reads.push(started.elapsed());
    }
    let cost = ReadCost::of_reads(&reads);
    let lanes = [
        (
            FAST_SOURCE,
            Lane::Fast,
            cost.map_or(SourceCadence::Fast, ReadCost::cadence),
        ),
        (
            SLOW_SOURCE,
            Lane::Slow,
            SourceCadence::Slow { every: SLOW_EVERY },
        ),
    ];
    let channels_of = |lane: Lane, name: &str| -> Vec<Channel> {
        link.channels
            .iter()
            .filter(|channel| channel.lane == lane)
            .map(|channel| channel.channel(name))
            .collect()
    };
    let lane_channels: Vec<Vec<Channel>> = lanes
        .iter()
        .map(|&(name, lane, _)| channels_of(lane, name))
        .collect();
    let link = Arc::new(Mutex::new(link));
    let mut opened = Vec::new();
    for ((name, lane, cadence), channels) in lanes.into_iter().zip(lane_channels) {
        if channels.is_empty() {
            continue;
        }
        let detail = match (lane, cost) {
            (Lane::Fast, Some(cost)) => format!("{detail}, {cost}"),
            _ => detail.to_owned(),
        };
        opened.push(OpenedSource {
            report: SourceReport {
                name: name.to_owned(),
                state: SourceState::Available {
                    channels: u16::try_from(channels.len()).unwrap_or(u16::MAX),
                },
                detail,
            },
            source: Some(PawnioSource {
                name,
                lane,
                cadence,
                channels,
                link: Arc::clone(&link),
            }),
        });
    }
    Ok(opened)
}

/// What `blackbox doctor` reports about `PawnIO` for `setting`: it goes as far as the recorder
/// does when it opens the sources, up to the worker's handshake, then stops the worker.
#[must_use]
pub fn pawnio_doctor_state(setting: Result<PawnioSetting, String>) -> PawnioState {
    match start_first_worker(setting, WorkerKind::Cpu) {
        Ok(mut ready) => {
            if let Err(error) = ready.worker.child.kill() {
                tracing::debug!(%error, "the PawnIO worker had already ended");
            }
            PawnioState::Ready {
                channels: ready.channels.len(),
                detail: ready.detail,
            }
        }
        Err(refusal) => refusal.doctor_state(),
    }
}

/// A first worker that listed its channels, and what starting another needs.
#[derive(Debug)]
struct ReadyWorker {
    exe: PathBuf,
    job: Option<KillOnCloseJob>,
    worker: Worker,
    channels: Vec<PlannedChannel>,
    detail: String,
}

/// Why `PawnIO` isn't used.
#[derive(Debug)]
enum Refusal {
    TurnedOff,
    BadSettings(String),
    NotInstalled,
    NeedsElevation,
    NothingToRead(String),
    Failed(String),
}

impl Refusal {
    /// The report the recorder keeps in the ring.
    fn source_state(self) -> SourceState {
        match self {
            Self::TurnedOff => SourceState::Absent {
                reason: format!("turned off by `pawnio = off` in {SETTINGS_FILE}"),
            },
            Self::BadSettings(reason) => SourceState::Failed {
                reason: format!("left off, since {reason}"),
            },
            Self::NotInstalled => SourceState::Absent {
                reason: INSTALL_HINT.to_owned(),
            },
            Self::NeedsElevation => SourceState::Absent {
                reason: "the PawnIO driver is installed, but only an elevated recorder, such as \
                         the service, can use it"
                    .to_owned(),
            },
            Self::NothingToRead(reason) => SourceState::Absent { reason },
            Self::Failed(reason) => SourceState::Failed { reason },
        }
    }

    /// What `blackbox doctor` says.
    fn doctor_state(self) -> PawnioState {
        match self {
            Self::TurnedOff => PawnioState::TurnedOff,
            Self::BadSettings(reason) => PawnioState::BadSettings { reason },
            Self::NotInstalled => PawnioState::NotInstalled,
            Self::NeedsElevation => PawnioState::NeedsElevation,
            Self::NothingToRead(reason) => PawnioState::NothingToRead { reason },
            Self::Failed(reason) => PawnioState::Failed { reason },
        }
    }
}

/// Checks `setting` and the device, then starts a worker and reads its handshake.
fn start_first_worker(
    setting: Result<PawnioSetting, String>,
    kind: WorkerKind,
) -> Result<ReadyWorker, Refusal> {
    match setting {
        Ok(PawnioSetting::On) => {}
        Ok(PawnioSetting::Off) => return Err(Refusal::TurnedOff),
        Err(reason) => return Err(Refusal::BadSettings(reason)),
    }
    match PawnioModule::probe() {
        DeviceState::Usable => {}
        DeviceState::NotInstalled => return Err(Refusal::NotInstalled),
        DeviceState::NeedsElevation => return Err(Refusal::NeedsElevation),
        DeviceState::Unusable(error) => {
            return Err(Refusal::Failed(format!(
                "the PawnIO device didn't open: {error}"
            )));
        }
    }
    let exe = env::current_exe()
        .map_err(|error| Refusal::Failed(format!("the program's own path is unknown: {error}")))?;
    let job = match KillOnCloseJob::try_new() {
        Ok(job) => Some(job),
        Err(error) => {
            tracing::warn!(%error, "the PawnIO worker will run without a job to end it with the recorder");
            None
        }
    };
    let Started { worker, handshake } = Worker::start(&exe, job.as_ref(), kind)
        .map_err(|failure| Refusal::Failed(failure.reason))?;
    match handshake {
        Handshake::Ready { channels, detail } => Ok(ReadyWorker {
            exe,
            job,
            worker,
            channels,
            detail,
        }),
        Handshake::Absent { reason } => Err(Refusal::NothingToRead(reason)),
        Handshake::Failed { reason } => Err(Refusal::Failed(reason)),
    }
}

impl Source for PawnioSource {
    fn name(&self) -> &str {
        self.name
    }

    fn cadence(&self) -> SourceCadence {
        self.cadence
    }

    fn channels(&self) -> &[Channel] {
        &self.channels
    }

    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        let mut link = self.link.lock().map_err(|_| {
            SourceError::new("the other PawnIO source panicked mid-read".to_owned())
        })?;
        let read = link.read(self.lane)?;
        for (slot, value) in values.iter_mut().zip(read) {
            *slot = value;
        }
        Ok(())
    }
}

/// The worker process both sources share, and how to start another.
#[derive(Debug)]
struct Link {
    kind: WorkerKind,
    exe: PathBuf,
    job: Option<KillOnCloseJob>,
    worker: Option<Worker>,
    /// Workers killed for not answering that haven't ended yet, as when a driver call they
    /// are in never returns. No new worker starts while one is left, so a stuck driver
    /// doesn't collect a stuck process per retry.
    left_behind: Vec<Child>,
    /// The channels the first worker listed, which every later one must list too.
    channels: Vec<PlannedChannel>,
}

impl Link {
    /// One read of `lane` from the worker, starting one if none runs.
    fn read(&mut self, lane: Lane) -> Result<Vec<Option<f64>>, SourceError> {
        self.left_behind
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        if !self.left_behind.is_empty() {
            return Err(SourceError::new(
                "an earlier PawnIO worker is still stuck in the driver, so no new one starts"
                    .to_owned(),
            ));
        }
        let worker = if let Some(worker) = &mut self.worker {
            worker
        } else {
            {
                let Started { worker, handshake } =
                    match Worker::start(&self.exe, self.job.as_ref(), self.kind) {
                        Ok(started) => started,
                        Err(failure) => {
                            self.left_behind.extend(failure.child);
                            return Err(SourceError::new(failure.reason));
                        }
                    };
                let same = matches!(&handshake, Handshake::Ready { channels, .. } if *channels == self.channels);
                if !same {
                    return Err(SourceError::new(format!(
                        "a new PawnIO worker didn't list the channels the first one did: {handshake:?}"
                    )));
                }
                tracing::info!("a new PawnIO worker started");
                self.worker.insert(worker)
            }
        };
        let expected = self
            .channels
            .iter()
            .filter(|channel| channel.lane == lane)
            .count();
        match worker.exchange(lane, expected) {
            Ok(Ok(values)) => Ok(values),
            Ok(Err(reason)) => Err(SourceError::new(reason)),
            Err(reason) => {
                if let Some(mut worker) = self.worker.take() {
                    if let Err(error) = worker.child.kill() {
                        tracing::debug!(%error, "the PawnIO worker had already ended");
                    }
                    self.left_behind.push(worker.child);
                }
                Err(SourceError::new(format!(
                    "the PawnIO worker was stopped: {reason}"
                )))
            }
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(mut worker) = self.worker.take()
            && let Err(error) = worker.child.kill()
        {
            tracing::debug!(%error, "the PawnIO worker had already ended");
        }
    }
}

/// A running worker process: its input, and its output's lines as a reader thread hands them
/// over, so a wait for a line can time out.
#[derive(Debug)]
struct Worker {
    child: Child,
    input: ChildStdin,
    lines: Receiver<io::Result<String>>,
}

impl Worker {
    /// Starts `exe pawnio-worker` in `job` and reads its handshake. It runs above normal
    /// priority: under all-core load, each move to another core otherwise waits out a time slice.
    fn start(
        exe: &Path,
        job: Option<&KillOnCloseJob>,
        kind: WorkerKind,
    ) -> Result<Started, StartFailure> {
        use std::io::BufRead as _;
        use std::os::windows::process::CommandExt as _;

        let mut child = Command::new(exe)
            .arg(kind.command())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | ABOVE_NORMAL_PRIORITY_CLASS)
            .spawn()
            .map_err(|error| StartFailure {
                reason: format!("the PawnIO worker didn't start: {error}"),
                child: None,
            })?;
        if let Some(job) = job
            && let Err(error) = job.assign(&child)
        {
            tracing::warn!(%error, "the PawnIO worker runs outside the recorder's job");
        }
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(StartFailure::kill(
                child,
                "the PawnIO worker's pipes are missing".to_owned(),
            ));
        };
        let (sender, lines) = mpsc::channel();
        let reader = Builder::new()
            .name("blackbox pawnio reader".to_owned())
            .spawn(move || {
                for line in BufReader::new(output).lines() {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = reader {
            return Err(StartFailure::kill(
                child,
                format!("the PawnIO reader thread didn't start: {error}"),
            ));
        }
        let worker = Self {
            child,
            input,
            lines,
        };
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let mut reader = HandshakeReader::default();
        loop {
            let line = match worker.next_line(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) => line,
                Err(reason) => {
                    return Err(StartFailure::kill(
                        worker.child,
                        format!("{reason} during the handshake"),
                    ));
                }
            };
            match reader.accept(&line) {
                Ok(Some(handshake)) => return Ok(Started { worker, handshake }),
                Ok(None) => {}
                Err(error) => return Err(StartFailure::kill(worker.child, error.to_string())),
            }
        }
    }

    /// Asks for one read of `lane`, which has `expected` channels. The outer error means the
    /// worker is broken; the inner one that it answered that the lane couldn't be read.
    fn exchange(
        &mut self,
        lane: Lane,
        expected: usize,
    ) -> Result<Result<Vec<Option<f64>>, String>, String> {
        use std::io::Write as _;

        writeln!(self.input, "{}", WorkerRequest::Read(lane))
            .and_then(|()| self.input.flush())
            .map_err(|error| format!("writing to it failed: {error}"))?;
        let answer = self.next_line(REPLY_TIMEOUT)?;
        match WorkerLine::parse(&answer).map_err(|error| error.to_string())? {
            WorkerLine::Values {
                lane: answered,
                values,
            } if answered == lane && values.len() == expected => Ok(Ok(values)),
            WorkerLine::Error {
                lane: answered,
                reason,
            } if answered == lane => Ok(Err(reason)),
            _ => Err(format!(
                "it answered a read of the {lane} lane with {answer:?}"
            )),
        }
    }

    /// The next line of output, waiting up to `timeout`.
    fn next_line(&self, timeout: Duration) -> Result<String, String> {
        match self.lines.recv_timeout(timeout) {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(error)) => Err(format!("reading from it failed: {error}")),
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "it didn't answer within {} ms",
                timeout.as_millis()
            )),
            Err(RecvTimeoutError::Disconnected) => Err("it exited".to_owned()),
        }
    }
}

/// A worker that started, and what it said first.
#[derive(Debug)]
struct Started {
    worker: Worker,
    handshake: Handshake,
}

/// Why a worker didn't start, and the process, killed, when there was one.
#[derive(Debug)]
struct StartFailure {
    reason: String,
    child: Option<Child>,
}

impl StartFailure {
    /// Kills `child`, which failed to start properly for `reason`.
    fn kill(mut child: Child, reason: String) -> Self {
        if let Err(error) = child.kill() {
            tracing::debug!(%error, "the PawnIO worker had already ended");
        }
        Self {
            reason,
            child: Some(child),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::{env, fs, process};

    use blackbox_core::pawnio::{Lane, PlannedChannel};
    use blackbox_core::{Prominence, Unit};

    use super::Link;

    /// A batch file that speaks the worker's protocol in place of `blackbox pawnio-worker`:
    /// its handshake lists `cpu.package.temperature`, and it answers `answers` reads with 45
    /// before it exits.
    fn stand_in(test: &str, answers: u32) -> PathBuf {
        let dir = env::temp_dir().join(format!("blackbox-pawnio-{test}-{}", process::id()));
        fs::create_dir_all(&dir).expect("a test directory");
        let script = dir.join("worker.cmd");
        let body = format!(
            "@echo off\r\n\
             if not \"%1\"==\"pawnio-worker\" exit /b 2\r\n\
             echo blackbox-pawnio 1\r\n\
             echo channel fast celsius summary cpu.package.temperature\r\n\
             echo ready stand-in\r\n\
             set left={answers}\r\n\
             :loop\r\n\
             if %left%==0 exit /b 0\r\n\
             set request=\r\n\
             set /p request=\r\n\
             if errorlevel 1 exit /b 0\r\n\
             if \"%request%\"==\"read fast\" echo values fast 45\r\n\
             set /a left=%left%-1\r\n\
             goto loop\r\n"
        );
        fs::write(&script, body).expect("the stand-in is written");
        script
    }

    fn link(exe: PathBuf, key: &str) -> Link {
        Link {
            kind: super::WorkerKind::Cpu,
            exe,
            job: None,
            worker: None,
            left_behind: Vec::new(),
            channels: vec![PlannedChannel {
                lane: Lane::Fast,
                unit: Unit::Celsius,
                prominence: Prominence::Summary,
                key: key.to_owned(),
            }],
        }
    }

    fn remove(script: &Path) {
        if let Some(dir) = script.parent() {
            fs::remove_dir_all(dir).expect("the test directory should be removable");
        }
    }

    #[test]
    fn a_worker_answers_each_read_and_is_replaced_when_it_exits() {
        let script = stand_in("replaced", 2);
        let mut link = link(script.clone(), "cpu.package.temperature");
        assert_eq!(
            link.read(Lane::Fast)
                .expect("the first worker starts and answers"),
            [Some(45.0)],
            "the first read"
        );
        assert_eq!(
            link.read(Lane::Fast).expect("a second answer"),
            [Some(45.0)],
            "the second read"
        );
        let error = link.read(Lane::Fast).expect_err("the worker has exited");
        assert!(
            error.to_string().contains("exited"),
            "the error says it exited: {error}"
        );
        assert!(link.worker.is_none(), "the dead worker is dropped");
        let values = match link.read(Lane::Fast) {
            Ok(values) => values,
            Err(error) => {
                assert!(
                    error.to_string().contains("still stuck") && !link.left_behind.is_empty(),
                    "only waiting for the old worker to end: {error}"
                );
                for child in &mut link.left_behind {
                    child.wait().expect("the old worker ends");
                }
                link.read(Lane::Fast)
                    .expect("a new worker starts once the old one has ended")
            }
        };
        assert_eq!(values, [Some(45.0)], "the new worker's first read");
        drop(link);
        remove(&script);
    }

    #[test]
    fn a_new_worker_must_list_the_same_channels() {
        let script = stand_in("mismatch", 1);
        let mut link = link(script.clone(), "cpu.tctl");
        let error = link.read(Lane::Fast).expect_err("different channels");
        assert!(
            error.to_string().contains("didn't list the channels"),
            "the error names the mismatch: {error}"
        );
        drop(link);
        remove(&script);
    }
}
