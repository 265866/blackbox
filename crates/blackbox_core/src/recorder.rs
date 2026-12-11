use std::collections::HashMap;
use std::fmt::Display;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, Builder, JoinHandle};
use std::time::{Duration, Instant};
use std::{io, mem, panic};

use crate::board::Board;
use crate::channel::{Channel, Prominence};
use crate::clock::Clock;
use crate::mono_nanos::MonoNanos;
use crate::ring::{
    BlockDevice, Catalog, DataBlockBuilder, RingError, RingWriter, SessionEnd, SessionInfo,
};
use crate::sample::Sample;
use crate::schedule::{HealthChange, Schedule};
use crate::source::{Source, SourceCadence, SourceReport, SourceState};
use crate::ticker::{Tick, Ticker, TickerFor};
use crate::unit::Unit;
use crate::utc_micros::UtcMicros;

/// The fast lane's period: a sample of every channel is taken this often, and every fast source
/// is read this often.
pub const FAST_PERIOD: Duration = Duration::from_millis(100);

/// How often the samples taken so far are written to the ring and made durable.
pub const COMMIT_PERIOD: Duration = Duration::from_millis(250);

/// How long a stop waits for the source workers, after the final commit and the clean-shutdown
/// marker, before it leaves behind the ones still stuck in a read.
pub const STOP_DEADLINE: Duration = Duration::from_secs(2);

/// The samples the fast lane may get ahead of the writer, 60 s, before it drops new ones.
const SAMPLE_QUEUE: usize = 600;

/// The samples kept for a retry while commits fail, 2 minutes; older ones are dropped.
const MAX_PENDING: usize = 1200;

/// The longest a failing source waits between retries.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// How long a read may run before the log calls its source stuck.
const STUCK_AFTER: Duration = Duration::from_secs(5);

/// The channels the recorder measures about itself, ahead of every source's.
const INTERVAL: usize = 0;
const BUSY: usize = 1;
const COMMIT: usize = 2;

/// Reads every source on a worker thread of its own and writes samples to the ring until told
/// to stop.
///
/// Each source's worker reads it every [`SourceCadence::period`] and puts its values on a board
/// of the latest value of every channel. The fast lane copies the board into a sample every
/// 100 ms, with each value's age, and the calling thread commits the samples to the ring every
/// 250 ms. A read that never returns, such as a driver call during a GPU reset, stalls only its
/// own worker: its channels keep their last values and age while the rest keep updating, and
/// the stop leaves that worker behind.
#[derive(Debug)]
pub struct Recorder<C> {
    clock: C,
    channels: Vec<Channel>,
    sources: Vec<PlacedSource>,
    reports: Vec<SourceReport>,
    stop_deadline: Duration,
}

/// A source and where its channels start on the board.
#[derive(Debug)]
struct PlacedSource {
    source: Box<dyn Source>,
    offset: usize,
}

/// What a recording did, for the log when it stops.
#[derive(Debug, Clone)]
pub struct RecordSummary {
    /// The session it recorded.
    pub session: SessionInfo,
    /// The frames written to the ring.
    pub frames: u64,
    /// The commits that succeeded.
    pub commits: u64,
    /// The commits that failed and were retried.
    pub failed_commits: u64,
    /// Samples dropped because the writer fell more than a minute behind, or commits failed
    /// for more than two minutes.
    pub dropped_samples: u64,
    /// The longest a successful commit took.
    pub max_commit_latency: Duration,
    /// The sources whose read was still stuck when the stop deadline passed.
    pub abandoned_sources: Vec<String>,
}

/// Why a recording can't start or didn't stop cleanly.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    /// A ticker couldn't be made.
    #[error("the ticker of {what} couldn't be made: {message}")]
    Ticker {
        /// What it was for, such as `the sampler` or a source's name.
        what: String,
        /// The error.
        message: String,
    },
    /// A thread couldn't be started.
    #[error("starting a recorder thread failed: {0}")]
    Thread(io::Error),
    /// The ring failed to open or to take the clean-shutdown marker.
    #[error(transparent)]
    Ring(RingError),
}

impl<C: Clock + Send + Sync + 'static> Recorder<C> {
    /// A recorder of `sources`, with `reports` saying what each source, available or not,
    /// found on this machine.
    ///
    /// A source with a channel whose id another channel already has is left out, and so is a
    /// source whose channels would make more than one ring block holds; its report says why.
    pub fn new(sources: Vec<Box<dyn Source>>, mut reports: Vec<SourceReport>, clock: C) -> Self {
        let mut channels = vec![
            Channel::new(
                "sampler.interval",
                Unit::Milliseconds,
                "recorder",
                Prominence::Summary,
            ),
            Channel::new(
                "sampler.busy",
                Unit::Milliseconds,
                "recorder",
                Prominence::Detail,
            ),
            Channel::new(
                "ring.commit",
                Unit::Milliseconds,
                "recorder",
                Prominence::Detail,
            ),
        ];
        let mut taken: HashMap<u32, String> = channels
            .iter()
            .map(|channel| (channel.id.raw(), channel.key.clone()))
            .collect();
        let mut placed = Vec::with_capacity(sources.len());
        for source in sources {
            if let Some(reason) = id_clash(&taken, source.channels()) {
                tracing::warn!(source = source.name(), reason, "source left out");
                mark_failed(&mut reports, source.name(), reason);
                continue;
            }
            let count = channels.len() + source.channels().len();
            if !DataBlockBuilder::fits_alone(count) {
                let reason =
                    format!("its channels would make {count}, more than a ring block holds");
                tracing::warn!(source = source.name(), reason, "source left out");
                mark_failed(&mut reports, source.name(), reason);
                continue;
            }
            for channel in source.channels() {
                taken.insert(channel.id.raw(), channel.key.clone());
            }
            let offset = channels.len();
            channels.extend_from_slice(source.channels());
            placed.push(PlacedSource { source, offset });
        }
        Self {
            clock,
            channels,
            sources: placed,
            reports,
            stop_deadline: STOP_DEADLINE,
        }
    }

    /// The catalog the ring records for this session.
    #[must_use]
    pub fn catalog(&self) -> Catalog {
        Catalog {
            channels: self.channels.clone(),
            sources: self.reports.clone(),
        }
    }

    /// Records into the ring on `device` until the tickers `ticker` makes stop, then writes the
    /// remaining samples and the clean-shutdown marker, and waits up to [`STOP_DEADLINE`] for
    /// the source workers.
    ///
    /// # Errors
    ///
    /// Returns an error when a ticker or a thread can't be made, the ring can't be opened, or
    /// the clean-shutdown marker can't be written. A commit that fails while recording is
    /// logged and retried instead.
    pub fn run<D, T, E>(
        self,
        device: D,
        mut ticker: impl FnMut(TickerFor<'_>) -> Result<T, E>,
    ) -> Result<RecordSummary, RecorderError>
    where
        D: BlockDevice,
        T: Ticker + Send + 'static,
        E: Display,
    {
        let catalog = self.catalog();
        let Self {
            clock,
            channels,
            sources,
            reports,
            stop_deadline,
        } = self;
        for report in &reports {
            log_report(report);
        }
        let sampler_ticker =
            ticker(TickerFor::Sampler).map_err(|error| ticker_error("the sampler", &error))?;
        let writer_ticker =
            ticker(TickerFor::Writer).map_err(|error| ticker_error("the writer", &error))?;
        let mut source_tickers = Vec::with_capacity(sources.len());
        for placed in &sources {
            let name = placed.source.name();
            let period = placed.source.cadence().period();
            source_tickers.push(
                ticker(TickerFor::Source { name, period })
                    .map_err(|error| ticker_error(name, &error))?,
            );
        }
        let mut writer =
            RingWriter::open(device, &catalog, clock.utc()).map_err(RecorderError::Ring)?;
        log_start(writer.session());
        let shared = Arc::new(Shared {
            clock,
            names: sources
                .iter()
                .map(|placed| placed.source.name().to_owned())
                .collect(),
            state: Mutex::new(State {
                board: Board::new(channels.len()),
                reading_since: vec![None; sources.len()],
                stuck: vec![false; sources.len()],
                fast_busy: Duration::ZERO,
            }),
            channels,
        });
        let (done_sender, done) = mpsc::channel();
        let mut workers = Vec::with_capacity(sources.len());
        for (index, (placed, ticker)) in sources.into_iter().zip(source_tickers).enumerate() {
            let name = placed.source.name().to_owned();
            let worker = Worker {
                placed,
                index,
                shared: Arc::clone(&shared),
                done: done_sender.clone(),
            };
            let handle = Builder::new()
                .name(format!("blackbox source {name}"))
                .spawn(move || worker.run(ticker))
                .map_err(RecorderError::Thread)?;
            workers.push(SpawnedWorker { name, handle });
        }
        drop(done_sender);
        let (sender, receiver) = mpsc::sync_channel(SAMPLE_QUEUE);
        let mut committer = Committer::default();
        let shared_ref: &Shared<C> = &shared;
        let dropped_by_sampler = thread::scope(|scope| {
            let sampler = scope.spawn(move || run_sampler(sampler_ticker, shared_ref, &sender));
            committer.run(writer_ticker, &receiver, &mut writer, shared_ref);
            sampler
                .join()
                .unwrap_or_else(|panic| panic::resume_unwind(panic))
        });
        let session = *writer.session();
        writer
            .finish(shared.clock.utc())
            .map_err(RecorderError::Ring)?;
        let abandoned_sources = stop_workers(workers, &done, stop_deadline);
        Ok(RecordSummary {
            session,
            frames: committer.frames,
            commits: committer.commits,
            failed_commits: committer.failed_commits,
            dropped_samples: committer.dropped + dropped_by_sampler,
            max_commit_latency: committer.max_latency,
            abandoned_sources,
        })
    }
}

fn ticker_error(what: &str, error: &impl Display) -> RecorderError {
    RecorderError::Ticker {
        what: what.to_owned(),
        message: error.to_string(),
    }
}

/// Why `channels` can't join the channels already `taken`, by id to key, or `None` when they
/// can.
fn id_clash(taken: &HashMap<u32, String>, channels: &[Channel]) -> Option<String> {
    let mut own: HashMap<u32, &str> = HashMap::new();
    for channel in channels {
        let id = channel.id.raw();
        let first = taken
            .get(&id)
            .map(String::as_str)
            .or_else(|| own.get(&id).copied());
        if let Some(first) = first {
            return Some(format!(
                "its channel {} has the same id as the channel {first}",
                channel.key
            ));
        }
        own.insert(id, &channel.key);
    }
    None
}

/// Marks the report of the source `name` failed for `reason`, adding one if it has none.
fn mark_failed(reports: &mut Vec<SourceReport>, name: &str, reason: String) {
    let state = SourceState::Failed { reason };
    match reports.iter_mut().find(|report| report.name == name) {
        Some(report) => report.state = state,
        None => reports.push(SourceReport {
            name: name.to_owned(),
            state,
            detail: String::new(),
        }),
    }
}

/// What the recorder's threads share.
#[derive(Debug)]
struct Shared<C> {
    clock: C,
    channels: Vec<Channel>,
    names: Vec<String>,
    state: Mutex<State>,
}

/// The part of [`Shared`] that changes, behind its lock.
#[derive(Debug)]
struct State {
    board: Board,
    /// When each source's read in progress started, by source index.
    reading_since: Vec<Option<MonoNanos>>,
    /// Whether the log has called each source's read in progress stuck.
    stuck: Vec<bool>,
    /// The time the fast sources spent reading since the fast lane's last sample.
    fast_busy: Duration,
}

impl<C> Shared<C> {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("a recorder thread panicked while holding the board")
    }
}

/// A source on its worker thread.
#[derive(Debug)]
struct Worker<C> {
    placed: PlacedSource,
    index: usize,
    #[cfg_attr(
        dylint_lib = "trellis_lints",
        expect(
            shared_ownership,
            reason = "a worker stuck in a read is left behind when the recorder stops, so it \
                      can't borrow what the recorder owns"
        )
    )]
    shared: Arc<Shared<C>>,
    done: Sender<usize>,
}

impl<C: Clock> Worker<C> {
    /// Reads the source now and on each tick until `ticker` stops, backing off after
    /// failures, then reports this worker done.
    fn run<T: Ticker>(mut self, mut ticker: T) {
        let period = self.placed.source.cadence().period();
        let max_backoff = u64::try_from(MAX_BACKOFF.as_nanos() / period.as_nanos().max(1))
            .unwrap_or(u64::MAX)
            .max(1);
        let mut schedule = Schedule::new(&[1], max_backoff);
        let mut values = vec![None; self.placed.source.channels().len()];
        let mut tick = 0;
        loop {
            if schedule.is_due(0, tick) {
                self.read(&mut schedule, tick, &mut values);
            }
            if ticker.wait() == Tick::Stop {
                break;
            }
            tick += 1;
        }
        if self.done.send(self.index).is_err() {
            tracing::debug!(
                source = self.placed.source.name(),
                "the recorder stopped waiting for this source"
            );
        }
    }

    /// Reads the source once and puts its values on the board.
    fn read(&mut self, schedule: &mut Schedule, tick: u64, values: &mut [Option<f64>]) {
        let shared = &*self.shared;
        let source = &mut self.placed.source;
        values.fill(None);
        let start = shared.clock.mono();
        shared.lock().reading_since[self.index] = Some(start);
        let result = source.sample(values);
        let end = shared.clock.mono();
        let change = {
            let mut state = shared.lock();
            state.reading_since[self.index] = None;
            if mem::take(&mut state.stuck[self.index]) {
                tracing::info!(source = source.name(), "a stuck source read returned");
            }
            if source.cadence() == SourceCadence::Fast {
                state.fast_busy += end.since(start);
            }
            for (channel, &value) in values.iter().enumerate() {
                let value = if result.is_ok() { value } else { None };
                state.board.set(self.placed.offset + channel, value, end);
            }
            if result.is_ok() {
                schedule.succeeded(0, tick)
            } else {
                schedule.failed(0, tick)
            }
        };
        match (change, result) {
            (HealthChange::BecameUnavailable, Err(error)) => tracing::warn!(
                source = source.name(),
                %error,
                "source unavailable; retrying with a growing delay"
            ),
            (HealthChange::Recovered, _) => {
                tracing::info!(source = source.name(), "source recovered");
            }
            _ => {}
        }
    }
}

/// A worker thread and its source's name.
#[derive(Debug)]
struct SpawnedWorker {
    name: String,
    handle: JoinHandle<()>,
}

/// Waits up to `deadline` for every worker to report done on `done`, joins those that did,
/// and returns the names of those still stuck in a read, which are left behind.
fn stop_workers(
    workers: Vec<SpawnedWorker>,
    done: &Receiver<usize>,
    deadline: Duration,
) -> Vec<String> {
    let end = Instant::now() + deadline;
    let mut finished = vec![false; workers.len()];
    let mut remaining = workers.len();
    while remaining > 0 {
        let Ok(index) = done.recv_timeout(end.saturating_duration_since(Instant::now())) else {
            break;
        };
        if let Some(slot) = finished.get_mut(index)
            && !mem::replace(slot, true)
        {
            remaining -= 1;
        }
    }
    let mut abandoned = Vec::new();
    for (worker, finished) in workers.into_iter().zip(finished) {
        if finished || worker.handle.is_finished() {
            worker
                .handle
                .join()
                .unwrap_or_else(|panic| panic::resume_unwind(panic));
        } else {
            tracing::warn!(
                source = worker.name,
                "a source read is still stuck at the stop; leaving it behind"
            );
            abandoned.push(worker.name);
        }
    }
    abandoned
}

/// Takes a sample of every channel on each tick until `ticker` stops, and returns the number
/// of samples dropped because the writer fell behind.
fn run_sampler<C: Clock, T: Ticker>(
    mut ticker: T,
    shared: &Shared<C>,
    samples: &SyncSender<Sample>,
) -> u64 {
    let mut previous: Option<MonoNanos> = None;
    let mut dropped = 0;
    while ticker.wait() == Tick::Due {
        let now = shared.clock.mono();
        let readings = {
            let mut state = shared.lock();
            let interval = previous.map(|previous| millis(now.since(previous)));
            state.board.set(INTERVAL, interval, now);
            let busy = mem::take(&mut state.fast_busy);
            state.board.set(BUSY, Some(millis(busy)), now);
            report_stuck(&mut state, &shared.names, now);
            state.board.readings(&shared.channels, now)
        };
        previous = Some(now);
        let sample = Sample {
            mono: now,
            utc: shared.clock.utc(),
            readings,
        };
        match samples.try_send(sample) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => dropped += 1,
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
    dropped
}

/// Logs, once each, the sources whose read has run longer than [`STUCK_AFTER`] at `now`.
fn report_stuck(state: &mut State, names: &[String], now: MonoNanos) {
    let State {
        reading_since,
        stuck,
        ..
    } = state;
    for ((since, stuck), name) in reading_since.iter().zip(stuck.iter_mut()).zip(names) {
        if let Some(since) = since
            && !*stuck
            && now.since(*since) >= STUCK_AFTER
        {
            *stuck = true;
            tracing::warn!(
                source = name,
                "a source read hasn't returned for 5 s; its channels keep their last values \
                 and age"
            );
        }
    }
}

/// The writer's side: commits what the fast lane sent, keeping failed commits for a retry.
#[derive(Debug, Default)]
struct Committer {
    pending: Vec<Sample>,
    failing: bool,
    frames: u64,
    commits: u64,
    failed_commits: u64,
    dropped: u64,
    max_latency: Duration,
}

impl Committer {
    /// Commits on every tick until `ticker` stops, then commits everything the fast lane sends
    /// until it stops too.
    fn run<C: Clock, D: BlockDevice, T: Ticker>(
        &mut self,
        mut ticker: T,
        samples: &Receiver<Sample>,
        writer: &mut RingWriter<D>,
        shared: &Shared<C>,
    ) {
        while ticker.wait() == Tick::Due {
            self.pending.extend(samples.try_iter());
            self.commit(writer, shared);
        }
        self.pending.extend(samples.iter());
        self.commit(writer, shared);
    }

    fn commit<C: Clock, D: BlockDevice>(&mut self, writer: &mut RingWriter<D>, shared: &Shared<C>) {
        if self.pending.is_empty() {
            return;
        }
        let start = shared.clock.mono();
        match writer.commit(&self.pending) {
            Ok(report) => {
                let end = shared.clock.mono();
                let latency = end.since(start);
                self.max_latency = self.max_latency.max(latency);
                shared.lock().board.set(COMMIT, Some(millis(latency)), end);
                self.frames += report.frames as u64;
                self.commits += 1;
                self.pending.clear();
                if self.failing {
                    self.failing = false;
                    tracing::info!("ring commits succeed again");
                }
            }
            Err(error) => {
                self.failed_commits += 1;
                if !self.failing {
                    self.failing = true;
                    tracing::warn!(%error, "ring commit failed; keeping the samples to retry");
                }
                let excess = self.pending.len().saturating_sub(MAX_PENDING);
                self.pending.drain(..excess);
                self.dropped += excess as u64;
            }
        }
    }
}

/// `duration` in milliseconds.
fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn log_report(report: &SourceReport) {
    match &report.state {
        SourceState::Available { channels } => tracing::info!(
            source = report.name,
            channels,
            detail = report.detail,
            "source available"
        ),
        SourceState::Absent { reason } => {
            tracing::info!(source = report.name, reason, "source absent");
        }
        SourceState::Failed { reason } => {
            tracing::warn!(source = report.name, reason, "source failed");
        }
    }
}

fn log_start(session: &SessionInfo) {
    tracing::info!(session = session.session, "recording started");
    match session.previous.map(|previous| previous.end) {
        Some(SessionEnd::Clean { .. }) | None => {}
        Some(SessionEnd::Unclean { last_alive }) => tracing::warn!(
            last_alive_micros = last_alive.map(UtcMicros::micros),
            "the previous session stopped without a clean shutdown"
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::num::NonZeroU32;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{FAST_PERIOD, RecordSummary, Recorder};
    use crate::channel::{Channel, ChannelId, Prominence};
    use crate::clock::Clock;
    use crate::mono_nanos::MonoNanos;
    use crate::ring::RingSnapshot;
    use crate::ring::memory_device::MemoryDevice;
    use crate::sample::SampleReading;
    use crate::source::{Source, SourceCadence, SourceError, SourceReport, SourceState};
    use crate::ticker::{Tick, Ticker, TickerFor};
    use crate::unit::Unit;
    use crate::utc_micros::UtcMicros;

    /// 2030-01-01 00:00:00 UTC, the made-up start of every test session.
    const START_MICROS: i64 = 1_893_456_000_000_000;

    /// A clock that moves only when the test moves it.
    #[derive(Debug, Clone, Default)]
    struct ManualClock {
        #[cfg_attr(
            dylint_lib = "trellis_lints",
            expect(
                shared_ownership,
                reason = "the test moves the one clock that the recorder's threads read"
            )
        )]
        nanos: Arc<AtomicU64>,
    }

    impl ManualClock {
        fn advance(&self, by: Duration) {
            let nanos = u64::try_from(by.as_nanos()).expect("a short step");
            self.nanos.fetch_add(nanos, Ordering::SeqCst);
        }
    }

    impl Clock for ManualClock {
        fn mono(&self) -> MonoNanos {
            MonoNanos::from_nanos(self.nanos.load(Ordering::SeqCst))
        }

        fn utc(&self) -> UtcMicros {
            let micros =
                i64::try_from(self.nanos.load(Ordering::SeqCst) / 1000).expect("a short session");
            UtcMicros::from_micros(START_MICROS + micros)
        }
    }

    /// A ticker the test drives one tick at a time: each wait first says the work of the tick
    /// before is done.
    struct Lockstep {
        ticks: Receiver<Tick>,
        ready: Sender<()>,
    }

    impl Ticker for Lockstep {
        fn wait(&mut self) -> Tick {
            if self.ready.send(()).is_err() {
                return Tick::Stop;
            }
            self.ticks.recv().unwrap_or(Tick::Stop)
        }
    }

    /// The test's end of a [`Lockstep`].
    struct Beat {
        ticks: Sender<Tick>,
        ready: Receiver<()>,
    }

    impl Beat {
        /// Waits until the thread waits for its next tick, done with everything before.
        fn settle(&self) {
            self.ready
                .recv()
                .expect("the thread should come back for its next tick");
        }

        /// Ticks once and waits until the tick's work is done.
        fn tick(&self) {
            self.send(Tick::Due);
            self.settle();
        }

        fn send(&self, tick: Tick) {
            assert!(
                self.ticks.send(tick).is_ok(),
                "the thread should hold its ticker"
            );
        }
    }

    /// The test's ends of lockstep tickers, by what they drive: `sampler`, `writer` and each
    /// source's name.
    struct Beats(HashMap<String, Beat>);

    impl Beats {
        /// The beats of `names` and of the sampler and the writer, and fills `tickers` with the
        /// recorder's ends.
        fn new(names: &[&str], tickers: &mut HashMap<String, Lockstep>) -> Self {
            let mut beats = HashMap::new();
            for name in ["sampler", "writer"].iter().chain(names) {
                let (tick_sender, ticks) = mpsc::channel();
                let (ready, ready_receiver) = mpsc::channel();
                tickers.insert((*name).to_owned(), Lockstep { ticks, ready });
                beats.insert(
                    (*name).to_owned(),
                    Beat {
                        ticks: tick_sender,
                        ready: ready_receiver,
                    },
                );
            }
            Self(beats)
        }

        fn beat(&self, name: &str) -> &Beat {
            &self.0[name]
        }
    }

    /// Hands each of `tickers` out once, by what it drives.
    fn factory(
        mut tickers: HashMap<String, Lockstep>,
    ) -> impl FnMut(TickerFor<'_>) -> Result<Lockstep, String> {
        move |ticker_for| {
            let name = match ticker_for {
                TickerFor::Source { name, .. } => name,
                TickerFor::Sampler => "sampler",
                TickerFor::Writer => "writer",
            };
            tickers
                .remove(name)
                .ok_or_else(|| format!("no ticker for {name}"))
        }
    }

    /// A source of made-up values that counts its reads.
    #[derive(Debug)]
    struct Counting {
        name: &'static str,
        cadence: SourceCadence,
        channels: Vec<Channel>,
        reads: u32,
    }

    impl Counting {
        fn new(name: &'static str, cadence: SourceCadence, keys: &[&str]) -> Self {
            Self {
                name,
                cadence,
                channels: channels(name, keys),
                reads: 0,
            }
        }
    }

    impl Source for Counting {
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
            self.reads += 1;
            for value in values {
                *value = Some(f64::from(self.reads));
            }
            Ok(())
        }
    }

    /// A source whose every read fails.
    #[derive(Debug)]
    struct Broken {
        channels: Vec<Channel>,
    }

    impl Source for Broken {
        fn name(&self) -> &'static str {
            "broken"
        }

        fn cadence(&self) -> SourceCadence {
            SourceCadence::Fast
        }

        fn channels(&self) -> &[Channel] {
            &self.channels
        }

        fn sample(&mut self, _values: &mut [Option<f64>]) -> Result<(), SourceError> {
            Err(SourceError::new("the made-up device is gone".to_owned()))
        }
    }

    /// A source whose first read gives 1.0 and whose second never returns until the test drops
    /// the sender of `release`, as a driver call can hang during a GPU reset.
    #[derive(Debug)]
    struct Hanging {
        channels: Vec<Channel>,
        reads: u32,
        release: Receiver<()>,
    }

    impl Source for Hanging {
        fn name(&self) -> &'static str {
            "hanging"
        }

        fn cadence(&self) -> SourceCadence {
            SourceCadence::Fast
        }

        fn channels(&self) -> &[Channel] {
            &self.channels
        }

        fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
            self.reads += 1;
            if self.reads > 1 {
                let released = self.release.recv();
                return Err(SourceError::new(format!(
                    "released by the test: {released:?}"
                )));
            }
            values.fill(Some(1.0));
            Ok(())
        }
    }

    fn channels(source: &str, keys: &[&str]) -> Vec<Channel> {
        keys.iter()
            .map(|key| Channel::new(key, Unit::Count, source, Prominence::Detail))
            .collect()
    }

    fn every_ten_seconds() -> SourceCadence {
        SourceCadence::Slow {
            every: NonZeroU32::new(10).expect("non-zero"),
        }
    }

    fn available(name: &str, channels: u16) -> SourceReport {
        SourceReport {
            name: name.to_owned(),
            state: SourceState::Available { channels },
            detail: String::new(),
        }
    }

    fn reading(readings: &[SampleReading], key: &str) -> Option<SampleReading> {
        let id = ChannelId::of_key(key);
        readings
            .iter()
            .copied()
            .find(|reading| reading.channel == id)
    }

    /// Runs `recorder` on `device` on a thread of its own with lockstep tickers for the
    /// sampler, the writer and each of `names`, while `drive` moves them, and returns its
    /// summary.
    fn record(
        recorder: Recorder<ManualClock>,
        device: &mut MemoryDevice,
        names: &[&str],
        drive: impl FnOnce(&Beats),
    ) -> RecordSummary {
        let mut tickers = HashMap::new();
        let beats = Beats::new(names, &mut tickers);
        thread::scope(|scope| {
            let running = scope.spawn(move || recorder.run(device, factory(tickers)));
            drive(&beats);
            running
                .join()
                .expect("the recorder shouldn't panic")
                .expect("the recording should stop cleanly")
        })
    }

    #[test]
    fn every_sample_holds_each_source_latest_value_and_the_stop_is_clean() {
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(Counting::new(
                "fast",
                SourceCadence::Fast,
                &["fast.a", "fast.b"],
            )),
            Box::new(Counting::new("slow", every_ten_seconds(), &["slow.a"])),
        ];
        let clock = ManualClock::default();
        let recorder = Recorder::new(sources, Vec::new(), clock.clone());
        let mut device = MemoryDevice::new(64);
        let summary = record(recorder, &mut device, &["fast", "slow"], |beats| {
            for name in ["sampler", "writer", "fast", "slow"] {
                beats.beat(name).settle();
            }
            for _ in 0..7 {
                beats.beat("fast").tick();
                clock.advance(FAST_PERIOD);
                beats.beat("sampler").tick();
            }
            beats.beat("writer").tick();
            for name in ["sampler", "fast", "slow", "writer"] {
                beats.beat(name).send(Tick::Stop);
            }
        });
        assert_eq!(summary.frames, 7, "one frame per sampler tick");
        assert_eq!(summary.dropped_samples, 0, "nothing dropped");
        assert!(summary.abandoned_sources.is_empty(), "every worker stopped");

        let snapshot = RingSnapshot::read(&mut device).expect("readable");
        assert!(
            snapshot
                .session()
                .is_some_and(|session| session.clean_stop.is_some()),
            "the clean-shutdown marker"
        );
        let keys: Vec<&str> = snapshot
            .catalog()
            .expect("a catalog")
            .channels
            .iter()
            .map(|channel| channel.key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "sampler.interval",
                "sampler.busy",
                "ring.commit",
                "fast.a",
                "fast.b",
                "slow.a"
            ],
            "built-in channels, then each source's in order"
        );
        let frames = snapshot.frames_within(Duration::from_secs(60));
        assert_eq!(frames.len(), 7, "every frame is in the ring");
        for (index, frame) in frames.iter().enumerate() {
            let readings = &frame.sample.readings;
            let fast = reading(readings, "fast.a").expect("a fast value");
            assert_eq!(
                f64::from(fast.value),
                f64::from(u32::try_from(index).expect("small")) + 2.0,
                "the read before frame {index}, after the first read at the start"
            );
            assert_eq!(fast.age_ms, 100, "read 100 ms before the sample");
            let slow = reading(readings, "slow.a").expect("a slow value");
            assert_eq!(
                slow.value, 1.0,
                "the slow source was read once, at the start"
            );
            assert_eq!(
                u64::from(slow.age_ms),
                100 * (u64::try_from(index).expect("small") + 1),
                "the slow value ages between its reads"
            );
        }
    }

    #[test]
    fn a_hung_source_only_ages_and_the_stop_leaves_it_behind() {
        let (release, released) = mpsc::channel();
        let hanging = Hanging {
            channels: channels("hanging", &["hanging.value"]),
            reads: 0,
            release: released,
        };
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(hanging),
            Box::new(Counting::new("steady", SourceCadence::Fast, &["steady.a"])),
        ];
        let clock = ManualClock::default();
        let mut recorder = Recorder::new(sources, Vec::new(), clock.clone());
        recorder.stop_deadline = Duration::from_millis(200);
        let mut device = MemoryDevice::new(64);
        let mut stop_started = None;
        let summary = record(recorder, &mut device, &["hanging", "steady"], |beats| {
            for name in ["sampler", "writer", "hanging", "steady"] {
                beats.beat(name).settle();
            }
            beats.beat("hanging").send(Tick::Due);
            for _ in 0..5 {
                beats.beat("steady").tick();
                clock.advance(FAST_PERIOD);
                beats.beat("sampler").tick();
            }
            beats.beat("writer").tick();
            stop_started = Some(Instant::now());
            for name in ["sampler", "steady", "writer"] {
                beats.beat(name).send(Tick::Stop);
            }
        });
        let stop_took = stop_started.expect("the stop was sent").elapsed();
        assert!(
            stop_took < Duration::from_secs(2),
            "the stop waits 200 ms for the hung worker, not for its read: {stop_took:?}"
        );
        assert_eq!(
            summary.abandoned_sources,
            ["hanging"],
            "the hung worker is left behind"
        );
        assert_eq!(summary.frames, 5, "every sampler tick made a frame");

        let snapshot = RingSnapshot::read(&mut device).expect("readable");
        assert!(
            snapshot
                .session()
                .is_some_and(|session| session.clean_stop.is_some()),
            "the clean-shutdown marker is written despite the hung worker"
        );
        let frames = snapshot.frames_within(Duration::from_secs(60));
        for (index, frame) in frames.iter().enumerate() {
            let readings = &frame.sample.readings;
            let steady = reading(readings, "steady.a").expect("a steady value");
            assert_eq!(
                f64::from(steady.value),
                f64::from(u32::try_from(index).expect("small")) + 2.0,
                "the other source keeps updating"
            );
            assert_eq!(steady.age_ms, 100, "fresh");
            let hung = reading(readings, "hanging.value").expect("the last value stays");
            assert_eq!(hung.value, 1.0, "the value from before the hang");
            assert_eq!(
                u64::from(hung.age_ms),
                100 * (u64::try_from(index).expect("small") + 1),
                "the hung channel's age grows with every sample"
            );
        }
        drop(release);
    }

    #[test]
    fn a_failing_source_never_stops_the_recorder() {
        let broken = Broken {
            channels: channels("broken", &["broken.value"]),
        };
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(broken),
            Box::new(Counting::new("fast", SourceCadence::Fast, &["fast.a"])),
        ];
        let clock = ManualClock::default();
        let recorder = Recorder::new(sources, Vec::new(), clock.clone());
        let mut device = MemoryDevice::new(64);
        let summary = record(recorder, &mut device, &["broken", "fast"], |beats| {
            for name in ["sampler", "writer", "broken", "fast"] {
                beats.beat(name).settle();
            }
            for _ in 0..5 {
                beats.beat("broken").tick();
                beats.beat("fast").tick();
                clock.advance(FAST_PERIOD);
                beats.beat("sampler").tick();
            }
            for name in ["sampler", "broken", "fast", "writer"] {
                beats.beat(name).send(Tick::Stop);
            }
        });
        assert_eq!(summary.frames, 5, "every tick still makes a frame");
        let snapshot = RingSnapshot::read(&mut device).expect("readable");
        for frame in snapshot.frames_within(Duration::from_secs(60)) {
            let readings = &frame.sample.readings;
            assert!(
                reading(readings, "broken.value").is_none(),
                "the broken source has no readings"
            );
            assert!(
                reading(readings, "fast.a").is_some(),
                "the other source still records"
            );
        }
    }

    #[test]
    fn a_source_with_a_taken_channel_id_is_left_out_and_reported() {
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(Counting::new("one", SourceCadence::Fast, &["same.key"])),
            Box::new(Counting::new(
                "two",
                SourceCadence::Fast,
                &["two.own", "same.key"],
            )),
            Box::new(Counting::new(
                "three",
                SourceCadence::Fast,
                &["three.a", "three.a"],
            )),
        ];
        let reports = vec![
            available("one", 1),
            available("two", 2),
            available("three", 2),
        ];
        let recorder = Recorder::new(sources, reports, ManualClock::default());
        let catalog = recorder.catalog();
        let keys: Vec<&str> = catalog
            .channels
            .iter()
            .map(|channel| channel.key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "sampler.interval",
                "sampler.busy",
                "ring.commit",
                "same.key"
            ],
            "only the first source's channels"
        );
        assert_eq!(catalog.sources[0], available("one", 1), "kept");
        assert_eq!(
            catalog.sources[1].state,
            SourceState::Failed {
                reason: "its channel same.key has the same id as the channel same.key".to_owned()
            },
            "another source's id"
        );
        assert_eq!(
            catalog.sources[2].state,
            SourceState::Failed {
                reason: "its channel three.a has the same id as the channel three.a".to_owned()
            },
            "two of its own channels"
        );
    }

    #[test]
    fn a_source_that_would_overflow_a_block_is_left_out() {
        let keys: Vec<String> = (0..400).map(|index| format!("many.{index}")).collect();
        let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(Counting::new("small", SourceCadence::Fast, &["small.a"])),
            Box::new(Counting::new("many", SourceCadence::Fast, &key_refs)),
            Box::new(Counting::new("after", SourceCadence::Fast, &["after.a"])),
        ];
        let reports = vec![
            available("small", 1),
            available("many", 400),
            available("after", 1),
        ];
        let catalog = Recorder::new(sources, reports, ManualClock::default()).catalog();
        let keys: Vec<&str> = catalog
            .channels
            .iter()
            .map(|channel| channel.key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "sampler.interval",
                "sampler.busy",
                "ring.commit",
                "small.a",
                "after.a"
            ],
            "the sources before and after it still record"
        );
        assert_eq!(
            catalog.sources[1].state,
            SourceState::Failed {
                reason: "its channels would make 404, more than a ring block holds".to_owned()
            },
            "the status says why"
        );
        assert_eq!(catalog.sources[2], available("after", 1), "kept");
    }
}
