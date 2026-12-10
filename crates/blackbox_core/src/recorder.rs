use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Duration;
use std::{panic, thread};

use crate::board::Board;
use crate::channel::{Channel, Prominence};
use crate::clock::Clock;
use crate::latency_histogram::LatencyHistogram;
use crate::mono_nanos::MonoNanos;
use crate::ring::{
    BlockDevice, Catalog, DataBlockBuilder, RingError, RingWriter, SessionEnd, SessionInfo,
};
use crate::sample::Sample;
use crate::schedule::{HealthChange, Schedule};
use crate::source::{Source, SourceCadence, SourceReport, SourceState};
use crate::ticker::{Tick, Ticker};
use crate::unit::Unit;
use crate::utc_micros::UtcMicros;

/// The fast lane's period: every fast source is read and a sample is taken this often.
pub const FAST_PERIOD: Duration = Duration::from_millis(100);

/// The slow lane's period, the unit of [`SourceCadence::Slow`].
pub const SLOW_PERIOD: Duration = Duration::from_secs(1);

/// How often the samples taken so far are written to the ring and made durable.
pub const COMMIT_PERIOD: Duration = Duration::from_millis(250);

/// The samples the fast lane may get ahead of the writer, 60 s, before it drops new ones.
const SAMPLE_QUEUE: usize = 600;

/// The samples kept for a retry while commits fail, 2 minutes; older ones are dropped.
const MAX_PENDING: usize = 1200;

/// The longest a failing source waits between retries, in lane ticks: a minute.
const MAX_BACKOFF_TICKS: u64 = 600;

/// The channels the recorder measures about itself, ahead of every source's.
const INTERVAL: usize = 0;
const BUSY: usize = 1;
const COMMIT: usize = 2;

/// Reads every source on its lane and writes the samples to the ring until told to stop.
///
/// Three threads share the work. The fast lane reads the fast sources every 100 ms and takes
/// a sample of every channel; the slow lane reads the slow sources once a second, so a slow or
/// stuck read never delays a sample; and the calling thread commits the samples to the ring
/// every 250 ms. The fast lane never waits on the disk.
#[derive(Debug)]
pub struct Recorder<C> {
    clock: C,
    channels: Vec<Channel>,
    fast: Lane,
    slow: Lane,
    reports: Vec<SourceReport>,
}

/// The tickers of a recorder's three threads.
#[derive(Debug)]
pub struct RecorderTickers<T> {
    /// Ticks every [`FAST_PERIOD`].
    pub fast: T,
    /// Ticks every [`SLOW_PERIOD`].
    pub slow: T,
    /// Ticks every [`COMMIT_PERIOD`].
    pub commit: T,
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
    /// How long each successful commit took.
    pub commit_latency: LatencyHistogram,
}

/// Why a recording can't start or didn't stop cleanly.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    /// Two channels have the same id.
    #[error("the channels {first} and {second} have the same id")]
    DuplicateChannel {
        /// The first channel's key.
        first: String,
        /// The second channel's key.
        second: String,
    },
    /// The channels don't fit in one ring block.
    #[error("{count} channels are more than one ring block holds")]
    TooManyChannels {
        /// The number of channels.
        count: usize,
    },
    /// The ring failed to open or to take the clean-shutdown marker.
    #[error(transparent)]
    Ring(RingError),
}

impl<C: Clock + Sync> Recorder<C> {
    /// A recorder of `sources`, with `reports` saying what each source, available or not,
    /// found on this machine.
    ///
    /// # Errors
    ///
    /// Returns an error when two channels share an id or there are more channels than a sample
    /// can hold.
    pub fn try_new(
        sources: Vec<Box<dyn Source>>,
        reports: Vec<SourceReport>,
        clock: C,
    ) -> Result<Self, RecorderError> {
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
        let mut fast_sources = Vec::new();
        let mut slow_sources = Vec::new();
        for source in sources {
            match source.cadence() {
                SourceCadence::Fast => fast_sources.push(source),
                SourceCadence::Slow { .. } => slow_sources.push(source),
            }
        }
        let fast = Lane::new(fast_sources, &mut channels);
        let slow = Lane::new(slow_sources, &mut channels);
        let mut seen: HashMap<u32, &str> = HashMap::new();
        for channel in &channels {
            if let Some(first) = seen.insert(channel.id.raw(), &channel.key) {
                return Err(RecorderError::DuplicateChannel {
                    first: first.to_owned(),
                    second: channel.key.clone(),
                });
            }
        }
        if !DataBlockBuilder::fits_alone(channels.len()) {
            return Err(RecorderError::TooManyChannels {
                count: channels.len(),
            });
        }
        Ok(Self {
            clock,
            channels,
            fast,
            slow,
            reports,
        })
    }

    /// The catalog the ring records for this session.
    #[must_use]
    pub fn catalog(&self) -> Catalog {
        Catalog {
            channels: self.channels.clone(),
            sources: self.reports.clone(),
        }
    }

    /// Records into the ring on `device` until the tickers stop, then writes the remaining
    /// samples and the clean-shutdown marker.
    ///
    /// # Errors
    ///
    /// Returns an error when the ring can't be opened or the clean-shutdown marker can't be
    /// written. A commit that fails while recording is logged and retried instead.
    pub fn run<D, T>(
        self,
        device: D,
        tickers: RecorderTickers<T>,
    ) -> Result<RecordSummary, RecorderError>
    where
        D: BlockDevice,
        T: Ticker + Send,
    {
        let catalog = self.catalog();
        let Self {
            clock,
            channels,
            fast,
            slow,
            reports,
        } = self;
        for report in &reports {
            log_report(report);
        }
        let mut writer =
            RingWriter::open(device, &catalog, clock.utc()).map_err(RecorderError::Ring)?;
        log_start(writer.session());
        let board = Mutex::new(Board::new(channels.len()));
        let shared = Shared {
            clock: &clock,
            board: &board,
            channels: &channels,
        };
        let (sender, receiver) = mpsc::sync_channel(SAMPLE_QUEUE);
        let RecorderTickers {
            fast: fast_ticker,
            slow: slow_ticker,
            commit: commit_ticker,
        } = tickers;
        let mut committer = Committer::default();
        let dropped_by_fast_lane = thread::scope(|scope| {
            let shared = &shared;
            let fast_lane = scope.spawn(move || fast.run_sampling(fast_ticker, shared, &sender));
            let slow_lane = scope.spawn(move || slow.run(slow_ticker, shared));
            committer.run(commit_ticker, &receiver, &mut writer, shared);
            slow_lane
                .join()
                .unwrap_or_else(|panic| panic::resume_unwind(panic));
            fast_lane
                .join()
                .unwrap_or_else(|panic| panic::resume_unwind(panic))
        });
        let session = *writer.session();
        writer.finish(clock.utc()).map_err(RecorderError::Ring)?;
        Ok(RecordSummary {
            session,
            frames: committer.frames,
            commits: committer.commits,
            failed_commits: committer.failed_commits,
            dropped_samples: committer.dropped + dropped_by_fast_lane,
            commit_latency: committer.latency,
        })
    }
}

/// What the three threads share.
struct Shared<'run, C> {
    clock: &'run C,
    board: &'run Mutex<Board>,
    channels: &'run [Channel],
}

impl<C: Clock> Shared<'_, C> {
    /// Sets channel `index` on the board.
    fn set(&self, index: usize, value: Option<f64>, now: MonoNanos) {
        self.board
            .lock()
            .expect("a lane panicked while holding the board")
            .set(index, value, now);
    }
}

/// The sources one thread reads, and where their channels sit on the board.
struct Lane {
    sources: Vec<Box<dyn Source>>,
    offsets: Vec<usize>,
    schedule: Schedule,
    values: Vec<Option<f64>>,
}

impl Debug for Lane {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.sources.iter().map(|source| source.name()).collect();
        f.debug_struct("Lane")
            .field("sources", &names)
            .finish_non_exhaustive()
    }
}

impl Lane {
    /// A lane of `sources`, whose channels are appended to `channels`.
    fn new(sources: Vec<Box<dyn Source>>, channels: &mut Vec<Channel>) -> Self {
        let mut offsets = Vec::with_capacity(sources.len());
        let mut periods = Vec::with_capacity(sources.len());
        for source in &sources {
            offsets.push(channels.len());
            channels.extend_from_slice(source.channels());
            periods.push(match source.cadence() {
                SourceCadence::Fast => 1,
                SourceCadence::Slow { every } => u64::from(every.get()),
            });
        }
        Self {
            sources,
            offsets,
            schedule: Schedule::new(&periods, MAX_BACKOFF_TICKS),
            values: Vec::new(),
        }
    }

    /// Reads the sources due at `tick` and puts their values on the board.
    fn read_due<C: Clock>(&mut self, tick: u64, shared: &Shared<'_, C>) {
        for (index, source) in self.sources.iter_mut().enumerate() {
            if !self.schedule.is_due(index, tick) {
                continue;
            }
            let count = source.channels().len();
            self.values.clear();
            self.values.resize(count, None);
            let result = source.sample(&mut self.values);
            let now = shared.clock.mono();
            let offset = self.offsets[index];
            let change = {
                let mut board = shared
                    .board
                    .lock()
                    .expect("a lane panicked while holding the board");
                if result.is_ok() {
                    for (channel, &value) in self.values.iter().enumerate() {
                        board.set(offset + channel, value, now);
                    }
                    self.schedule.succeeded(index, tick)
                } else {
                    for channel in 0..count {
                        board.set(offset + channel, None, now);
                    }
                    self.schedule.failed(index, tick)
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

    /// Reads the sources on every tick until `ticker` stops.
    fn run<C: Clock, T: Ticker>(mut self, mut ticker: T, shared: &Shared<'_, C>) {
        let mut tick = 0;
        while ticker.wait() == Tick::Due {
            self.read_due(tick, shared);
            tick += 1;
        }
    }

    /// Reads the sources and sends a sample of every channel on each tick until `ticker`
    /// stops, and returns the number of samples dropped because the writer fell behind.
    fn run_sampling<C: Clock, T: Ticker>(
        mut self,
        mut ticker: T,
        shared: &Shared<'_, C>,
        samples: &SyncSender<Sample>,
    ) -> u64 {
        let mut tick = 0;
        let mut previous: Option<MonoNanos> = None;
        let mut dropped = 0;
        while ticker.wait() == Tick::Due {
            let start = shared.clock.mono();
            self.read_due(tick, shared);
            let end = shared.clock.mono();
            let interval = previous.map(|previous| millis(start.since(previous)));
            previous = Some(start);
            shared.set(INTERVAL, interval, end);
            shared.set(BUSY, Some(millis(end.since(start))), end);
            let readings = shared
                .board
                .lock()
                .expect("a lane panicked while holding the board")
                .readings(shared.channels, start);
            let sample = Sample {
                mono: start,
                utc: shared.clock.utc(),
                readings,
            };
            match samples.try_send(sample) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => dropped += 1,
                Err(TrySendError::Disconnected(_)) => break,
            }
            tick += 1;
        }
        dropped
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
    latency: LatencyHistogram,
}

impl Committer {
    /// Commits on every tick until `ticker` stops, then commits everything the fast lane sends
    /// until it stops too.
    fn run<C: Clock, D: BlockDevice, T: Ticker>(
        &mut self,
        mut ticker: T,
        samples: &Receiver<Sample>,
        writer: &mut RingWriter<D>,
        shared: &Shared<'_, C>,
    ) {
        while ticker.wait() == Tick::Due {
            self.pending.extend(samples.try_iter());
            self.commit(writer, shared);
        }
        self.pending.extend(samples.iter());
        self.commit(writer, shared);
    }

    fn commit<C: Clock, D: BlockDevice>(
        &mut self,
        writer: &mut RingWriter<D>,
        shared: &Shared<'_, C>,
    ) {
        if self.pending.is_empty() {
            return;
        }
        let start = shared.clock.mono();
        match writer.commit(&self.pending) {
            Ok(report) => {
                let end = shared.clock.mono();
                let latency = end.since(start);
                self.latency.record(latency);
                shared.set(COMMIT, Some(millis(latency)), end);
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
            tracing::warn!(source = report.name, reason, "source failed to open");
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
    use std::num::NonZeroU32;
    use std::time::Duration;

    use super::{Recorder, RecorderError, RecorderTickers};
    use crate::channel::{Channel, Prominence};
    use crate::clock::SystemClock;
    use crate::ring::RingSnapshot;
    use crate::ring::memory_device::MemoryDevice;
    use crate::source::{Source, SourceCadence, SourceError, SourceReport, SourceState};
    use crate::ticker::{Tick, Ticker};
    use crate::unit::Unit;

    /// A ticker that ticks a fixed number of times, then stops.
    struct Countdown(u32);

    impl Ticker for Countdown {
        fn wait(&mut self) -> Tick {
            if self.0 == 0 {
                Tick::Stop
            } else {
                self.0 -= 1;
                Tick::Due
            }
        }
    }

    /// A source of made-up values that counts its reads.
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
                channels: keys
                    .iter()
                    .map(|key| Channel::new(key, Unit::Count, name, Prominence::Detail))
                    .collect(),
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

    fn tickers(fast: u32, slow: u32, commit: u32) -> RecorderTickers<Countdown> {
        RecorderTickers {
            fast: Countdown(fast),
            slow: Countdown(slow),
            commit: Countdown(commit),
        }
    }

    fn every_ten_seconds() -> SourceCadence {
        SourceCadence::Slow {
            every: NonZeroU32::new(10).expect("non-zero"),
        }
    }

    #[test]
    fn every_fast_tick_becomes_a_frame_and_the_stop_is_clean() {
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(Counting::new(
                "fast",
                SourceCadence::Fast,
                &["fast.a", "fast.b"],
            )),
            Box::new(Counting::new("slow", every_ten_seconds(), &["slow.a"])),
        ];
        let recorder =
            Recorder::try_new(sources, Vec::new(), SystemClock::start()).expect("valid channels");
        let mut device = MemoryDevice::new(64);
        let summary = recorder
            .run(&mut device, tickers(7, 2, 3))
            .expect("recording");
        assert_eq!(summary.frames, 7, "one frame per fast tick");
        assert_eq!(summary.dropped_samples, 0, "nothing dropped");
        assert!(summary.commits >= 1, "at least the final commit");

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
            "built-in channels, then the fast lane's, then the slow lane's"
        );
        let frames = snapshot.frames_within(Duration::from_secs(60));
        assert_eq!(frames.len(), 7, "every frame is in the ring");
        let last = &frames[6].sample;
        let fast_a = snapshot.catalog().expect("catalog").channels[3].id;
        assert_eq!(
            last.readings
                .iter()
                .find(|reading| reading.channel == fast_a)
                .map(|reading| reading.value),
            Some(7.0),
            "the fast source was read on every tick"
        );
    }

    #[test]
    fn a_failing_source_never_stops_the_recorder() {
        let broken = Broken {
            channels: vec![Channel::new(
                "broken.value",
                Unit::Count,
                "broken",
                Prominence::Detail,
            )],
        };
        let broken_id = broken.channels[0].id;
        let fast = Counting::new("fast", SourceCadence::Fast, &["fast.a"]);
        let fast_id = fast.channels[0].id;
        let sources: Vec<Box<dyn Source>> = vec![Box::new(broken), Box::new(fast)];
        let recorder =
            Recorder::try_new(sources, Vec::new(), SystemClock::start()).expect("valid channels");
        let mut device = MemoryDevice::new(64);
        let summary = recorder
            .run(&mut device, tickers(5, 0, 1))
            .expect("recording");
        assert_eq!(summary.frames, 5, "every tick still makes a frame");
        let snapshot = RingSnapshot::read(&mut device).expect("readable");
        for frame in snapshot.frames_within(Duration::from_secs(60)) {
            assert!(
                frame
                    .sample
                    .readings
                    .iter()
                    .all(|reading| reading.channel != broken_id),
                "the broken source has no readings"
            );
            assert!(
                frame
                    .sample
                    .readings
                    .iter()
                    .any(|reading| reading.channel == fast_id),
                "the other source still records"
            );
        }
    }

    #[test]
    fn two_channels_with_one_key_are_refused() {
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(Counting::new("one", SourceCadence::Fast, &["same.key"])),
            Box::new(Counting::new("two", SourceCadence::Fast, &["same.key"])),
        ];
        assert!(
            matches!(
                Recorder::try_new(sources, Vec::new(), SystemClock::start()),
                Err(RecorderError::DuplicateChannel { .. })
            ),
            "duplicate keys"
        );
    }

    #[test]
    fn more_channels_than_a_block_holds_are_refused() {
        let keys: Vec<String> = (0..400).map(|index| format!("many.{index}")).collect();
        let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let sources: Vec<Box<dyn Source>> = vec![Box::new(Counting::new(
            "many",
            SourceCadence::Fast,
            &key_refs,
        ))];
        assert!(
            matches!(
                Recorder::try_new(sources, Vec::new(), SystemClock::start()),
                Err(RecorderError::TooManyChannels { count: 403 })
            ),
            "403 channels"
        );
    }

    #[test]
    fn the_catalog_keeps_the_source_reports() {
        let report = SourceReport {
            name: "nvml".to_owned(),
            state: SourceState::Absent {
                reason: "no NVIDIA driver".to_owned(),
            },
            detail: String::new(),
        };
        let recorder = Recorder::try_new(Vec::new(), vec![report.clone()], SystemClock::start())
            .expect("no channels but the built-in ones");
        assert_eq!(recorder.catalog().sources, [report], "the report");
    }
}
