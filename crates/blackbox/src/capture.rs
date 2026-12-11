use std::error::Error;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread::{self, Builder, JoinHandle};
use std::time::{Duration, Instant};

use blackbox_core::decode::{EventMessage, EventRecord, NoMessages};
use blackbox_core::incidents::{
    BootPass, CaptureQuery, CapturedEvent, EventKind, PendingSamples, RING_REACH, SAMPLE_WINDOW,
    SETTLE, Store, StoreAccess,
};
use blackbox_core::{
    Catalog, Clock as _, RingSnapshot, SampleFrame, SessionEnd, SystemClock, UtcMicros,
};
use blackbox_win::{
    EventSubscription, FileAccess, RingFile, StopEvent, SubscribedEvent, SubscriptionWake,
    SystemMessages,
};

/// How many events one read takes from a subscription, so a storm is saved and the stop
/// checked between reads.
const BATCH: usize = 256;

/// How often the thread wakes without new events: to finish a boot's verdict, copy samples and
/// delete old history.
const IDLE_WAKE: Duration = Duration::from_secs(60);

/// How often it wakes while samples wait to be copied.
const SAMPLE_WAKE: Duration = Duration::from_secs(5);

/// How long it waits, after reading events a subscription's signal woke it for, before it reads
/// again, so a storm commits about once a second rather than at every event.
const READ_GAP: Duration = Duration::from_secs(1);

/// How long a copy waits for the ring to hold the incident's time, which the recorder commits
/// within a second.
const RING_CATCH_UP: Duration = Duration::from_secs(10);

/// The least time between two reads of the whole ring for sample copies.
const RING_READ_GAP: Duration = Duration::from_secs(10);

/// The most unsaved events kept for a retry while the database refuses writes. Events past it
/// are read again from the saved bookmark when the recorder next starts.
const MAX_UNSAVED: usize = 100_000;

/// How often old history is deleted.
const PRUNE_EVERY: Duration = Duration::from_hours(24);

/// How long the recorder waits for the capture thread after it stops.
pub(crate) const JOIN_DEADLINE: Duration = Duration::from_secs(1);

/// What the capture thread starts from.
#[derive(Debug)]
pub(crate) struct CaptureStart {
    /// The incident database.
    pub(crate) database: PathBuf,
    /// Who may change it.
    pub(crate) access: FileAccess,
    /// The ring, read again for the samples before incidents found while recording.
    pub(crate) ring: PathBuf,
    /// How the recorder's session before this one ended, and its last samples.
    pub(crate) previous: PreviousRecording,
    /// The recorder's stop event.
    pub(crate) stop: StopEvent,
    /// Wakes the archive thread: once the database is ready, and when an event about a dump or
    /// a kernel report is saved.
    pub(crate) archive_wake: Option<Sender<()>>,
}

/// How the recorder's previous session ended, read from the ring before this one started.
#[derive(Debug, Default)]
pub(crate) struct PreviousRecording {
    /// How it ended.
    pub(crate) end: Option<SessionEnd>,
    /// Its channels.
    pub(crate) catalog: Option<Catalog>,
    /// Its samples of the minutes before it ended without its marker.
    pub(crate) frames: Vec<SampleFrame>,
}

impl PreviousRecording {
    /// How the session `snapshot`'s header records ended, with its samples of the
    /// [`SAMPLE_WINDOW`] before an unclean end.
    pub(crate) fn from_ring(snapshot: &RingSnapshot) -> Self {
        let Some(previous) = snapshot.last_session_end() else {
            return Self::default();
        };
        let frames = match previous.end {
            SessionEnd::Unclean {
                last_alive: Some(last),
            } => snapshot.frames_between(last.minus(SAMPLE_WINDOW), last),
            SessionEnd::Clean { .. } | SessionEnd::Unclean { last_alive: None } => Vec::new(),
        };
        Self {
            end: Some(previous.end),
            catalog: snapshot.catalog().cloned(),
            frames,
        }
    }
}

/// Starts the capture thread. It reads the event log into the incident database until `stop`
/// is signaled, and never holds anything the recorder's sampling or ring writes wait for: its
/// only link to them is the stop event and a second, read-only handle to the ring.
pub(crate) fn spawn(start: CaptureStart) -> Result<JoinHandle<()>, Box<dyn Error>> {
    Ok(Builder::new()
        .name("blackbox capture".to_owned())
        .spawn(move || {
            if let Err(error) = blackbox_win::enter_background_mode() {
                tracing::warn!(%error, "the capture thread runs at normal priority");
            }
            match Capture::open(&start) {
                Ok(mut capture) => capture.run(&start),
                Err(error) => tracing::error!(
                    %error,
                    "event capture is off; the recorder keeps recording samples"
                ),
            }
        })?)
}

/// Waits up to [`JOIN_DEADLINE`] for the capture thread to finish, and leaves it behind
/// otherwise, as a source stuck in a read is.
pub(crate) fn join(handle: JoinHandle<()>) {
    let end = Instant::now() + JOIN_DEADLINE;
    while !handle.is_finished() && Instant::now() < end {
        thread::sleep(Duration::from_millis(20));
    }
    if handle.is_finished() {
        if handle.join().is_err() {
            tracing::error!("the capture thread panicked");
        }
    } else {
        tracing::warn!("the capture thread is still writing at the stop; leaving it behind");
    }
}

/// The capture thread's state.
#[derive(Debug)]
struct Capture {
    store: Store,
    subscriptions: Vec<Channel>,
    messages: Option<SystemMessages>,
    clock: SystemClock,
    current_boot: UtcMicros,
    last_ring_read: Option<Instant>,
    last_prune: Instant,
}

/// One channel's subscription and the events read from it that the database hasn't taken yet.
#[derive(Debug)]
struct Channel {
    subscription: EventSubscription,
    unsaved: Vec<CapturedEvent>,
    bookmark: Option<String>,
    /// Set once unsaved events were dropped: the saved bookmark then stays before them for the
    /// rest of the run, so the next start reads them again.
    frozen: bool,
}

impl Capture {
    fn open(start: &CaptureStart) -> Result<Self, Box<dyn Error>> {
        blackbox_win::prepare_database_file(&start.database, start.access)?;
        let mut store = Store::open(&start.database, StoreAccess::Write)?;
        let clock = SystemClock::start();
        let now = clock.utc();
        let pruned = store.prune(now)?;
        if pruned > 0 {
            tracing::info!(incidents = pruned, "deleted history older than a year");
        }
        let snapshot = blackbox_win::take_system_snapshot(now);
        store.insert_snapshot(&snapshot)?;
        let current_boot = snapshot.boot.unwrap_or(now);
        let mut subscriptions = Vec::new();
        for query in CaptureQuery::ALL {
            let bookmark = store.bookmark(query.channel)?;
            match EventSubscription::open(query.channel, query.xpath, bookmark.as_deref()) {
                Ok(subscription) => {
                    tracing::info!(
                        channel = query.channel,
                        resumed = bookmark.is_some(),
                        "capturing events"
                    );
                    subscriptions.push(Channel {
                        subscription,
                        unsaved: Vec::new(),
                        bookmark: None,
                        frozen: false,
                    });
                }
                Err(error) => tracing::warn!(
                    channel = query.channel,
                    %error,
                    "this channel can't be subscribed to, so its events aren't captured; an \
                     account that can't read it, such as an unelevated one, gets this"
                ),
            }
        }
        let messages = match SystemMessages::open() {
            Ok(messages) => Some(messages),
            Err(error) => {
                tracing::warn!(%error, "bug check names are unavailable to the capture");
                None
            }
        };
        Ok(Self {
            store,
            subscriptions,
            messages,
            clock,
            current_boot,
            last_ring_read: None,
            last_prune: Instant::now(),
        })
    }

    fn run(&mut self, start: &CaptureStart) {
        wake_archive(start.archive_wake.as_ref());
        let mut boot_pass_due = true;
        let mut woke_for_events = false;
        loop {
            let saved = self.read_all(&start.stop);
            let boot_evidence = saved.boot_evidence;
            if saved.dump_evidence {
                wake_archive(start.archive_wake.as_ref());
            }
            let now = self.clock.utc();
            let settling = now < self.current_boot.plus(SETTLE + IDLE_WAKE);
            if boot_pass_due || boot_evidence || settling {
                self.classify_boots(start.previous.end, now, boot_pass_due || boot_evidence);
                boot_pass_due = false;
            }
            let waiting = self.copy_samples(start, now);
            if self.last_prune.elapsed() >= PRUNE_EVERY {
                self.last_prune = Instant::now();
                if let Err(error) = self.store.prune(now) {
                    tracing::warn!(%error, "old history couldn't be deleted");
                }
            }
            if woke_for_events && start.stop.wait_timeout(READ_GAP) {
                return;
            }
            let timeout = if waiting { SAMPLE_WAKE } else { IDLE_WAKE };
            let subscriptions: Vec<&EventSubscription> = self
                .subscriptions
                .iter()
                .map(|channel| &channel.subscription)
                .collect();
            match EventSubscription::wait(&subscriptions, &start.stop, timeout) {
                SubscriptionWake::Stop => return,
                wake => woke_for_events = wake == SubscriptionWake::Events,
            }
        }
    }

    /// Reads what every subscription has waiting into the database and groups it, until each
    /// reports no more, and returns what the saved events tell.
    fn read_all(&mut self, stop: &StopEvent) -> Saved {
        let mut saved = Saved::default();
        for index in 0..self.subscriptions.len() {
            loop {
                let read = self.read_batch(index);
                let batch = self.save(index);
                saved.boot_evidence |= batch.boot_evidence;
                saved.dump_evidence |= batch.dump_evidence;
                if read == 0 || stop.wait_timeout(Duration::ZERO) {
                    break;
                }
            }
        }
        saved
    }

    /// Reads one batch from the subscription at `index` into its unsaved events, and returns
    /// how many events it took.
    fn read_batch(&mut self, index: usize) -> usize {
        let Self {
            store,
            subscriptions,
            messages,
            ..
        } = self;
        let channel = &mut subscriptions[index];
        let batch = match channel.subscription.next_batch(BATCH) {
            Ok(batch) => batch,
            Err(error) => {
                tracing::warn!(
                    channel = channel.subscription.channel(),
                    %error,
                    "reading events failed; trying again at the next wake"
                );
                return 0;
            }
        };
        for event in &batch {
            if let Some(captured) =
                capture_one(&mut channel.subscription, event, store, messages.as_ref())
            {
                channel.unsaved.push(captured);
            }
            if let Err(error) = channel.subscription.mark_read(event) {
                tracing::warn!(%error, "the bookmark couldn't move past an event");
            }
        }
        if !batch.is_empty() && !channel.frozen {
            match channel.subscription.bookmark() {
                Ok(bookmark) => channel.bookmark = Some(bookmark),
                Err(error) => tracing::warn!(%error, "the bookmark couldn't be rendered"),
            }
        }
        if channel.unsaved.len() > MAX_UNSAVED {
            let dropped = channel.unsaved.len() - MAX_UNSAVED;
            channel.unsaved.drain(..dropped);
            channel.frozen = true;
            channel.bookmark = None;
            tracing::warn!(
                dropped,
                "the database has refused writes for long; the oldest unsaved events are read \
                 again from the saved bookmark at the next start"
            );
        }
        batch.len()
    }

    /// Saves the unsaved events of the subscription at `index` with their incidents, and
    /// returns what they tell.
    fn save(&mut self, index: usize) -> Saved {
        let channel = &mut self.subscriptions[index];
        if channel.unsaved.is_empty() && channel.bookmark.is_none() {
            return Saved::default();
        }
        let name = channel.subscription.channel().to_owned();
        let boot_evidence = channel
            .unsaved
            .iter()
            .any(|event| event.kind.is_boot_evidence() || event.kind == EventKind::KernelStarted);
        let dump_evidence = channel.unsaved.iter().any(|event| {
            matches!(
                event.kind,
                EventKind::BugCheck
                    | EventKind::BugCheckReport
                    | EventKind::KernelLiveDump
                    | EventKind::DumpWritten
            )
        });
        match self.store.insert_events(
            &name,
            &channel.unsaved,
            channel.bookmark.as_deref(),
            self.clock.utc(),
        ) {
            Ok(started) => {
                channel.unsaved.clear();
                channel.bookmark = None;
                if started.len() > 5 {
                    tracing::info!(incidents = started.len(), "new incidents");
                } else {
                    for incident in started {
                        tracing::info!(incident, "new incident");
                    }
                }
                Saved {
                    boot_evidence,
                    dump_evidence,
                }
            }
            Err(error) => {
                tracing::warn!(
                    channel = name,
                    %error,
                    "captured events couldn't be saved; trying again at the next wake"
                );
                Saved::default()
            }
        }
    }

    /// Classifies the boots not yet settled, and logs the incidents made or replaced when
    /// `log_changes` is set: the first pass, or one after new evidence, not one that only lets
    /// late evidence settle.
    fn classify_boots(&mut self, recording: Option<SessionEnd>, now: UtcMicros, log_changes: bool) {
        let pass = BootPass {
            recording,
            current_boot: Some(self.current_boot),
            now,
        };
        match self.store.classify_boots(&pass) {
            Ok(_) if !log_changes => {}
            Ok(changed) if changed.len() > 5 => {
                tracing::info!(
                    incidents = changed.len(),
                    "incidents from how sessions ended"
                );
            }
            Ok(changed) => {
                for incident in changed {
                    tracing::info!(incident, "incident from how a session ended");
                }
            }
            Err(error) => tracing::warn!(%error, "boots couldn't be classified"),
        }
    }

    /// Copies the samples of the incidents waiting for them, and returns whether any still
    /// wait.
    fn copy_samples(&mut self, start: &CaptureStart, now: UtcMicros) -> bool {
        let pending = match self.store.pending_samples() {
            Ok(pending) => pending,
            Err(error) => {
                tracing::warn!(%error, "pending sample copies couldn't be listed");
                return false;
            }
        };
        let mut ring: Option<RingSnapshot> = None;
        let mut waiting = false;
        for PendingSamples { incident, until } in pending {
            let from = until.minus(SAMPLE_WINDOW);
            let previous = &start.previous;
            let in_previous = matches!(
                previous.end,
                Some(SessionEnd::Unclean { last_alive: Some(last) }) if until <= last
            ) && !previous.frames.is_empty();
            let copied = if in_previous {
                let frames: Vec<SampleFrame> = previous
                    .frames
                    .iter()
                    .filter(|frame| (from..=until).contains(&frame.sample.utc))
                    .cloned()
                    .collect();
                Some(SampleCopy {
                    catalog: previous.catalog.clone(),
                    frames,
                })
            } else if until < now.minus(RING_REACH) {
                Some(SampleCopy::default())
            } else {
                if ring.is_none() && self.ring_read_allowed() {
                    ring = read_ring(&start.ring);
                }
                match &ring {
                    Some(snapshot)
                        if snapshot
                            .newest_frame()
                            .is_some_and(|newest| newest.sample.utc >= until)
                            || until < now.minus(RING_CATCH_UP) =>
                    {
                        Some(SampleCopy {
                            catalog: snapshot.catalog().cloned(),
                            frames: snapshot.frames_between(from, until),
                        })
                    }
                    _ => None,
                }
            };
            let Some(copy) = copied else {
                waiting = true;
                continue;
            };
            if let Err(error) =
                self.store
                    .attach_samples(incident, copy.catalog.as_ref(), &copy.frames)
            {
                tracing::warn!(incident, %error, "samples couldn't be saved");
            }
        }
        waiting
    }

    fn ring_read_allowed(&mut self) -> bool {
        let allowed = self
            .last_ring_read
            .is_none_or(|last| last.elapsed() >= RING_READ_GAP);
        if allowed {
            self.last_ring_read = Some(Instant::now());
        }
        allowed
    }
}

/// What the events a read saved tell.
#[derive(Debug, Clone, Copy, Default)]
struct Saved {
    /// Some tell how a Windows session ended, or that one started.
    boot_evidence: bool,
    /// Some are about a dump or a kernel report, which the archive may now copy and link.
    dump_evidence: bool,
}

/// Wakes the archive thread, if there is one; a full or gone channel needs no wake.
fn wake_archive(wake: Option<&Sender<()>>) {
    if let Some(wake) = wake
        && wake.send(()).is_err()
    {
        tracing::debug!("the archive thread has stopped");
    }
}

/// Samples to store for an incident.
#[derive(Debug, Default)]
struct SampleCopy {
    catalog: Option<Catalog>,
    frames: Vec<SampleFrame>,
}

/// The ring read again from `path`, or `None` when it can't be.
fn read_ring(path: &Path) -> Option<RingSnapshot> {
    let read = RingFile::open_for_reading(path)
        .map_err(|error| error.to_string())
        .and_then(|mut file| RingSnapshot::read(&mut file).map_err(|error| error.to_string()));
    match read {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            tracing::warn!(%error, "the ring couldn't be read for an incident's samples");
            None
        }
    }
}

/// `event` read, decoded and fingerprinted, or `None` when it is a repeat of a Windows Error
/// Reporting report already stored, can't be read, or isn't a kind the recorder keeps. Its
/// message is formatted only once it is known to be new, since formatting costs more than the
/// rest, and a storm of repeats is the common case.
fn capture_one(
    subscription: &mut EventSubscription,
    event: &SubscribedEvent,
    store: &Store,
    messages: Option<&SystemMessages>,
) -> Option<CapturedEvent> {
    let xml = match &event.xml {
        Ok(xml) => xml.clone(),
        Err(error) => {
            tracing::warn!(%error, "an event couldn't be rendered and is skipped");
            return None;
        }
    };
    let mut record = match EventRecord::from_xml(&xml, EventMessage::Unavailable(String::new())) {
        Ok(record) => record,
        Err(error) => {
            tracing::warn!(%error, "an event's XML couldn't be read and is skipped");
            return None;
        }
    };
    if let Some(report) = CapturedEvent::report_id_of(&record)
        && store.knows_report(report).unwrap_or(false)
    {
        return None;
    }
    let provider = mem::take(&mut record.provider);
    record.message = subscription.message(event, &provider);
    record.provider = provider;
    match messages {
        Some(messages) => CapturedEvent::new(record, xml, messages),
        None => CapturedEvent::new(record, xml, &NoMessages),
    }
}
