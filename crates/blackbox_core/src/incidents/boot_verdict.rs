use std::time::Duration;

use crate::decode::{BugCheck, EventRecord, Fingerprint};
use crate::incidents::boot_evidence::BootEvidence;
use crate::incidents::event_kind::EventKind;
use crate::incidents::incident_class::IncidentClass;
use crate::incidents::span::Span;
use crate::incidents::store::SETTLE;
use crate::incidents::stored_event::StoredEvent;
use crate::ring::SessionEnd;
use crate::utc_micros::{UtcMicros, UtcOffset};

/// The longest a session can have been silent before its boot for the end to count as sudden.
/// Restarting takes most of a minute, power-on self-test included, so a user who noticed a
/// freeze and reset the machine leaves a longer gap.
pub const SUDDEN_GAP: Duration = Duration::from_mins(2);

/// The longest silence before a boot that counts as a freeze. Past it, the machine may as well
/// have been off, which Windows can't tell apart from a hang.
pub const LONGEST_FREEZE: Duration = Duration::from_hours(1);

/// How much earlier than the real stop `EventLog` 6008's last-alive time is at the least:
/// Windows writes that stamp at most once a minute (`TimeStampInterval`). It can be far earlier:
/// the stamp reaches the disk with the registry, minutes late, and in a Hyper-V guest a
/// 14-minute session ended with it still at the session's start. So a gap within
/// [`SUDDEN_GAP`] and this proves a sudden stop, and a longer one proves nothing.
const ALIVE_STAMP_SLACK: Duration = Duration::from_mins(1);

/// How far before the end of a session the failures logged in it count as related.
const RELATED_BEFORE_END: Duration = Duration::from_mins(10);

/// Microseconds from 1601-01-01, where a `FILETIME` counts from, to the Unix epoch.
const FILETIME_EPOCH_MICROS: i64 = 11_644_473_600_000_000;

/// How one Windows session ended, decided by a fixed decision tree over the evidence Windows and
/// the recorder leave behind, with the reasons that led there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootVerdict {
    /// How the session ended.
    pub class: IncidentClass,
    /// One line about what happened.
    pub summary: String,
    /// The evidence that decided the class, one line each, in the order the tree read it.
    pub reasons: Vec<String>,
    /// The captured events this verdict rests on and the failures just before the end, by row.
    pub related: Vec<i64>,
    /// When the session was last known to be alive: the recorder's newest durable sample, or
    /// else `EventLog` 6008's last-alive time.
    pub last_alive: Option<UtcMicros>,
    /// From `last_alive` to the boot.
    pub gap: Option<Duration>,
    /// What to search for and group repeats by.
    pub fingerprint: Fingerprint,
}

impl BootVerdict {
    /// How the session before `evidence.boot` ended, or `None` when nothing says either way, as
    /// for the oldest boot in a log that has lost the events before it.
    ///
    /// The tree, in order: Kernel-Power 86 before the boot or in its first minutes, where
    /// Windows logs it after a critical shutdown, is a thermal shutdown. No sign of an
    /// unexpected end, and a sign of a clean one, is a clean shutdown. Otherwise a bug check
    /// code from Kernel-Power 41 or `BugCheck` 1001 decides between the crash key (`0xE2`), the
    /// power button bug check (`0x1C8`), and a bug check with or without its dump (volmgr 162
    /// says it was written, over a volmgr 46 or 161 that says it failed, which `BugCheck` 1001
    /// alone doesn't outweigh). Without a code, a power button timestamp or long press in
    /// Kernel-Power 41 is a held power button.
    /// What is left stopped with no word from Windows: the gap from the last sign of life to
    /// the boot tells a sudden reset or power loss ([`SUDDEN_GAP`] or less) from a session that
    /// went silent and was then reset or lost power (up to [`LONGEST_FREEZE`]).
    /// A `BlueScreen` report is no evidence: Windows Error Reporting logs a queued one again for
    /// months, so one after a boot can be from an older crash.
    #[must_use]
    pub fn classify(evidence: &BootEvidence<'_>) -> Option<Self> {
        let mut tree = Tree::new(evidence);
        let unexpected = tree.unexpected();
        if let Some(thermal) = tree.thermal() {
            tree.related.push(thermal.id);
            tree.reasons.push(format!(
                "Kernel-Power 86 at {}: Windows shut down for a critical thermal event",
                utc_text(thermal.record.time)
            ));
            return Some(tree.finish(
                IncidentClass::ThermalShutdown,
                "Windows shut down for a critical thermal event the firmware reported".to_owned(),
            ));
        }
        if !unexpected {
            return tree.clean();
        }
        let verdict = if let Some(bug_check) = tree.bug_check() {
            tree.bug_check_end(bug_check)
        } else if let Some(button) = tree.power_button() {
            tree.button_end(button)
        } else {
            tree.silent_end()
        };
        Some(verdict)
    }
}

/// The decision tree's state while it reads one boot's evidence.
#[derive(Debug)]
struct Tree<'events> {
    evidence: &'events BootEvidence<'events>,
    restart: Option<&'events StoredEvent>,
    reasons: Vec<String>,
    related: Vec<i64>,
    last_alive: Option<UtcMicros>,
}

/// A held power button, from Kernel-Power 41.
#[derive(Debug, Clone, Copy)]
struct Button {
    pressed_at: Option<UtcMicros>,
    long_press: bool,
}

impl<'events> Tree<'events> {
    fn new(evidence: &'events BootEvidence<'events>) -> Self {
        Self {
            evidence,
            restart: evidence
                .after
                .iter()
                .find(|event| event.kind == EventKind::UnexpectedRestart),
            reasons: Vec::new(),
            related: Vec::new(),
            last_alive: None,
        }
    }

    /// The first event of `kind` in the boot's first minutes.
    fn after(&self, kind: EventKind) -> Option<&'events StoredEvent> {
        self.evidence.after.iter().find(|event| event.kind == kind)
    }

    /// The last event of `kind` in the session before the boot.
    fn before(&self, kind: EventKind) -> Option<&'events StoredEvent> {
        self.evidence
            .before
            .iter()
            .rev()
            .find(|event| event.kind == kind)
    }

    /// The Kernel-Power 86 that tells how the session ended: one late in it, or one in the boot's
    /// first minutes, where Windows logs it after a critical shutdown. One in the session's own
    /// first [`SETTLE`] is about the session before it.
    fn thermal(&self) -> Option<&'events StoredEvent> {
        let started = self.before(EventKind::KernelStarted);
        self.before(EventKind::ThermalShutdown)
            .filter(|thermal| {
                started
                    .is_none_or(|started| thermal.record.time >= started.record.time.plus(SETTLE))
            })
            .or_else(|| self.after(EventKind::ThermalShutdown))
    }

    /// Whether anything says the session ended unexpectedly, noting what does.
    fn unexpected(&mut self) -> bool {
        let mut unexpected = false;
        if let Some(restart) = self.restart {
            self.related.push(restart.id);
            self.reasons.push(format!(
                "Kernel-Power 41 at {}: Windows started without having shut down cleanly",
                utc_text(restart.record.time)
            ));
            unexpected = true;
        }
        if let Some(dirty) = self.after(EventKind::DirtyShutdown) {
            self.related.push(dirty.id);
            let alive = last_alive_stamp(&dirty.record);
            self.reasons.push(match alive {
                Some(alive) => format!(
                    "EventLog 6008: the previous shutdown was unexpected; Windows was last \
                     known alive at {} (a stamp that can be minutes late)",
                    utc_text(alive)
                ),
                None => "EventLog 6008: the previous shutdown was unexpected".to_owned(),
            });
            unexpected = true;
        }
        if let Some(status) = self.after(EventKind::BootStatus)
            && status.record.field("LastShutdownGood") == Some("false")
        {
            self.related.push(status.id);
            self.reasons
                .push("Kernel-Boot 20: LastShutdownGood is false".to_owned());
            unexpected = true;
        }
        if !unexpected
            && self.clean_sign().is_none()
            && let Some(SessionEnd::Unclean { .. }) = self.evidence.recording
        {
            self.reasons.push(
                "Windows logged nothing about how the session ended, and the recorder stopped \
                 without its clean-shutdown marker"
                    .to_owned(),
            );
            unexpected = true;
        }
        unexpected
    }

    /// What says the session ended cleanly, if anything.
    fn clean_sign(&self) -> Option<String> {
        if let Some(stopped) = self.before(EventKind::KernelStopped) {
            return Some(format!(
                "Kernel-General 13 at {}: the operating system shut down",
                utc_text(stopped.record.time)
            ));
        }
        if let Some(stopped) = self.before(EventKind::LogStopped) {
            return Some(format!(
                "EventLog 6006 at {}: the event log service stopped at shutdown",
                utc_text(stopped.record.time)
            ));
        }
        self.after(EventKind::BootStatus)
            .filter(|status| status.record.field("LastShutdownGood") == Some("true"))
            .map(|_| "Kernel-Boot 20: LastShutdownGood is true".to_owned())
    }

    fn clean(mut self) -> Option<BootVerdict> {
        let sign = self.clean_sign()?;
        self.reasons.push(sign);
        if let Some(SessionEnd::Unclean { .. }) = self.evidence.recording {
            self.reasons.push(
                "the recorder stopped without its clean-shutdown marker, but Windows shut down \
                 cleanly, so the recorder was stopped first"
                    .to_owned(),
            );
        }
        Some(self.finish(
            IncidentClass::CleanShutdown,
            "Windows shut down cleanly".to_owned(),
        ))
    }

    /// The bug check before the boot, from the first of Kernel-Power 41 and `BugCheck` 1001
    /// that has one.
    fn bug_check(&mut self) -> Option<BugCheckSeen<'events>> {
        if let Some(restart) = self.restart
            && let Some(bug_check) = BugCheck::from_kernel_power(&restart.record)
        {
            return Some(BugCheckSeen {
                code: bug_check.code,
                event: restart,
            });
        }
        let event = self.after(EventKind::BugCheck)?;
        let bug_check = BugCheck::from_wer_text(event.record.field("param1")?)?;
        Some(BugCheckSeen {
            code: bug_check.code,
            event,
        })
    }

    fn bug_check_end(mut self, seen: BugCheckSeen<'events>) -> BootVerdict {
        let bug_check = self.after(EventKind::BugCheck);
        let written = self.after(EventKind::DumpWritten);
        let failed = self.after(EventKind::DumpFailed);
        let mut fingerprint_source = seen.event;
        for event in [bug_check, written, failed].into_iter().flatten() {
            self.related.push(event.id);
        }
        if let Some(event) = bug_check {
            fingerprint_source = event;
            self.reasons.push(format!(
                "BugCheck 1001 at {}: {}",
                utc_text(event.record.time),
                event.summary
            ));
        }
        self.reasons.push(format!(
            "bug check code 0x{:X} ({})",
            seen.code, fingerprint_source.fingerprint.search
        ));
        let class = match seen.code {
            0xe2 => {
                self.reasons
                    .push("0xE2 is MANUALLY_INITIATED_CRASH: the crash key was pressed".to_owned());
                IncidentClass::ManualCrash
            }
            0x1c8 => {
                self.reasons.push(
                    "0x1C8 is MANUALLY_INITIATED_POWER_BUTTON_HOLD: Windows turned a held power \
                     button into a bug check"
                        .to_owned(),
                );
                IncidentClass::PowerButtonBugCheck
            }
            _ if written.is_some() => {
                self.reasons
                    .push("volmgr 162: the crash dump was written".to_owned());
                IncidentClass::BugCheckWithDump
            }
            _ if failed.is_some() => {
                self.reasons.push(format!(
                    "volmgr {}: the crash dump couldn't be written",
                    failed.map_or(0, |event| event.record.event_id)
                ));
                IncidentClass::BugCheckWithoutDump
            }
            _ if bug_check.is_some() => {
                self.reasons
                    .push("Windows reported the bug check with its dump".to_owned());
                IncidentClass::BugCheckWithDump
            }
            _ => {
                self.reasons
                    .push("no volmgr 162 or BugCheck 1001 says a dump was written".to_owned());
                IncidentClass::BugCheckWithoutDump
            }
        };
        self.last_sign_of_life();
        let summary = fingerprint_source.summary.clone();
        let fingerprint = fingerprint_source.fingerprint.clone();
        let mut verdict = self.finish(class, summary);
        verdict.fingerprint = fingerprint;
        verdict
    }

    /// The power button press Kernel-Power 41 records, if any.
    fn power_button(&self) -> Option<Button> {
        let record = &self.restart?.record;
        let stamp = record
            .field("PowerButtonTimestamp")
            .and_then(|text| text.trim().parse::<i64>().ok())
            .filter(|&stamp| stamp != 0);
        let long_press = record.field("LongPowerButtonPressDetected") == Some("true");
        (stamp.is_some() || long_press).then(|| Button {
            pressed_at: stamp
                .map(|ticks| UtcMicros::from_micros(ticks / 10 - FILETIME_EPOCH_MICROS)),
            long_press,
        })
    }

    fn button_end(mut self, button: Button) -> BootVerdict {
        if button.long_press {
            self.reasons
                .push("Kernel-Power 41: LongPowerButtonPressDetected is true".to_owned());
        }
        if let Some(pressed) = button.pressed_at {
            self.reasons.push(format!(
                "Kernel-Power 41: PowerButtonTimestamp is {}, when Windows saw the button",
                utc_text(pressed)
            ));
        }
        let slack = self.last_sign_of_life();
        if let (Some(alive), Some(pressed)) = (self.last_alive, button.pressed_at) {
            self.reasons.push(if slack.is_zero() {
                format!(
                    "the recorder's last sample was {} before the button: the machine was \
                     frozen that long",
                    Span(pressed.since(alive))
                )
            } else {
                format!(
                    "the last-alive stamp was {} before the button: the machine was frozen for \
                     up to that long",
                    Span(pressed.since(alive))
                )
            });
        }
        let summary = match button.pressed_at {
            Some(pressed) => format!(
                "The power button was held until the machine turned off; Windows saw it at {}",
                utc_text(pressed)
            ),
            None => "The power button was held until the machine turned off".to_owned(),
        };
        let fingerprint = self.restart.map(|restart| restart.fingerprint.clone());
        let mut verdict = self.finish(IncidentClass::PowerButtonHold, summary);
        if let Some(fingerprint) = fingerprint {
            verdict.fingerprint = fingerprint;
        }
        verdict
    }

    /// A session that stopped with no bug check, button press or thermal event: the gap from the
    /// last sign of life to the boot decides between a sudden stop and a silence before it.
    fn silent_end(mut self) -> BootVerdict {
        if self.restart.is_some() {
            self.reasons
                .push("Kernel-Power 41 has no bug check code and no power button press".to_owned());
        }
        let slack = self.last_sign_of_life();
        let gap = self.last_alive.map(|alive| self.evidence.boot.since(alive));
        let from_stamp = slack > Duration::ZERO;
        let class = match gap {
            Some(gap) if from_stamp && gap > SUDDEN_GAP + slack => {
                self.reasons.push(format!(
                    "Windows' last-alive stamp is {} before the boot, but Windows can write that \
                     stamp minutes late, so a freeze can't be told from a sudden stop",
                    Span(gap)
                ));
                IncidentClass::HardResetOrPowerLoss
            }
            Some(gap) if gap > SUDDEN_GAP + slack && gap <= LONGEST_FREEZE + slack => {
                self.reasons.push(format!(
                    "{} passed between the last sign of life and the boot, longer than a \
                     restart takes ({}): the machine went silent, then was reset, or lost power \
                     and was switched back on, which Windows can't tell apart",
                    Span(gap),
                    Span(SUDDEN_GAP + slack)
                ));
                IncidentClass::SilentThenReset
            }
            Some(gap) if gap > LONGEST_FREEZE + slack => {
                self.reasons.push(format!(
                    "{} passed between the last sign of life and the boot: the machine was off \
                     or hung that long, which Windows can't tell apart",
                    Span(gap)
                ));
                IncidentClass::HardResetOrPowerLoss
            }
            Some(gap) => {
                self.reasons.push(format!(
                    "only {} passed between the last sign of life and the boot, about as long \
                     as a restart takes, so it stopped suddenly",
                    Span(gap)
                ));
                IncidentClass::HardResetOrPowerLoss
            }
            None => {
                self.reasons.push(
                    "nothing says when the session was last alive, so a freeze can't be told \
                     from a sudden stop"
                        .to_owned(),
                );
                IncidentClass::HardResetOrPowerLoss
            }
        };
        let asleep = self.restart.is_some_and(|restart| {
            restart
                .record
                .field("SleepInProgress")
                .is_some_and(|value| !matches!(value.trim(), "" | "0"))
        });
        if asleep {
            self.reasons.push(
                "Kernel-Power 41: SleepInProgress is set, so it was going to sleep or waking, \
                 and the gap includes time asleep"
                    .to_owned(),
            );
        }
        let mut summary = match (class, gap) {
            (IncidentClass::SilentThenReset, Some(gap)) => format!(
                "Went silent, then was reset or lost power and was switched back on: silent for \
                 {} before Windows started again, with no bug check or button press",
                Span(gap)
            ),
            (_, Some(gap)) if !from_stamp || gap <= SUDDEN_GAP + slack => format!(
                "Stopped with no bug check or button press, {} before Windows started again",
                Span(gap)
            ),
            _ => "Stopped with no bug check or button press".to_owned(),
        };
        if asleep && gap.is_some() {
            summary.push_str("; the gap includes time asleep");
        }
        let fingerprint = self.restart.map(|restart| restart.fingerprint.clone());
        let mut verdict = self.finish(class, summary);
        if let Some(fingerprint) = fingerprint {
            verdict.fingerprint = fingerprint;
        }
        verdict
    }

    /// Takes the session's last sign of life from the recorder's newest sample, or else from
    /// `EventLog` 6008's last-alive stamp, and returns how much earlier than the real stop that
    /// can be: nothing for the recorder, [`ALIVE_STAMP_SLACK`] for the stamp.
    fn last_sign_of_life(&mut self) -> Duration {
        if self.alive_from_recording() {
            return Duration::ZERO;
        }
        match self
            .after(EventKind::DirtyShutdown)
            .and_then(|dirty| last_alive_stamp(&dirty.record))
        {
            Some(alive) => {
                self.last_alive = Some(alive);
                ALIVE_STAMP_SLACK
            }
            None => Duration::ZERO,
        }
    }

    /// Takes the session's last sign of life from the recorder's newest sample when the
    /// recorder stopped without its marker, and says whether it did.
    fn alive_from_recording(&mut self) -> bool {
        match self.evidence.recording {
            Some(SessionEnd::Unclean {
                last_alive: Some(last),
            }) => {
                self.reasons.push(format!(
                    "the recorder's newest durable sample is from {}, {} before the boot, with \
                     no clean-shutdown marker",
                    utc_text(last),
                    Span(self.evidence.boot.since(last))
                ));
                self.last_alive = Some(last);
                true
            }
            Some(SessionEnd::Clean { at }) => {
                self.reasons.push(format!(
                    "the recorder had stopped cleanly at {}, before the end",
                    utc_text(at)
                ));
                false
            }
            Some(SessionEnd::Unclean { last_alive: None }) | None => false,
        }
    }

    /// The verdict, with the failures logged just before the session's end added as related
    /// events.
    fn finish(mut self, class: IncidentClass, summary: String) -> BootVerdict {
        let end = self.last_alive.unwrap_or(self.evidence.boot);
        let from = end.minus(RELATED_BEFORE_END);
        for event in self.evidence.before {
            let failure = IncidentClass::of_live_event(event.kind, event.record.level).is_some()
                || event.kind == EventKind::ThermalShutdown;
            if failure && (from..=end).contains(&event.record.time) {
                self.related.push(event.id);
            }
        }
        self.related.sort_unstable();
        self.related.dedup();
        let gap = self.last_alive.map(|alive| self.evidence.boot.since(alive));
        BootVerdict {
            class,
            summary,
            reasons: self.reasons,
            related: self.related,
            last_alive: self.last_alive,
            gap,
            fingerprint: Fingerprint {
                search: class.to_string(),
                grouping_key: class.as_str().to_owned(),
            },
        }
    }
}

/// A bug check code and the event it came from.
#[derive(Debug, Clone, Copy)]
struct BugCheckSeen<'events> {
    code: u32,
    event: &'events StoredEvent,
}

/// `EventLog` 6008's last-alive time: its binary data holds two `SYSTEMTIME`s, local and then
/// UTC, of the last stamp Windows wrote while it ran.
pub(crate) fn last_alive_stamp(record: &EventRecord) -> Option<UtcMicros> {
    let binary = record.binary.as_ref()?;
    let utc = binary.get(16..32)?;
    let field = |index: usize| -> Option<u16> {
        let bytes = utc.get(index * 2..index * 2 + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    };
    UtcMicros::parse_utc(&format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        field(0)?,
        field(1)?,
        field(3)?,
        field(4)?,
        field(5)?,
        field(6)?,
        field(7)?
    ))
}

/// `at` in UTC, as stored reasons print it, such as `2026-12-07 21:13:35.642 UTC`. Reasons
/// are kept as text, so they name the clock rather than depend on the reader's.
pub(crate) fn utc_text(at: UtcMicros) -> String {
    let local = at.local(UtcOffset::UTC).to_string();
    format!("{} UTC", local.trim_end_matches(" UTC+00:00"))
}
