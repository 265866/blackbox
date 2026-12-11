//! Tests of the store, the boot classifier and the grouping, against temporary databases.
//!
//! The events are shaped like the ones this machine logged, with their `Computer` and
//! `Security` parts left out; the field values are made up or are public constants, such as
//! bug check codes and a power button timestamp.

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process};

use crate::channel::{Channel, ChannelId, Prominence};
use crate::decode::{EventMessage, EventRecord, NoMessages};
use crate::incidents::{
    BootPass, CapturedEvent, Incident, IncidentClass, IncidentReport, RecordingEnd, RecordingStop,
    Store, StoreAccess, StoreError, SystemSnapshot,
};
use crate::mono_nanos::MonoNanos;
use crate::ring::Catalog;
use crate::sample::{Sample, SampleFrame, SampleReading};
use crate::unit::Unit;
use crate::utc_micros::{UtcMicros, UtcOffset};

/// A fresh directory for one test's database, removed first if an earlier run left it.
fn scratch(test: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("blackbox-incidents-{test}-{}", process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("an old test directory should be removable");
    }
    fs::create_dir(&dir).expect("a test directory");
    dir
}

fn open(dir: &Path) -> Store {
    Store::open(&dir.join("blackbox.db"), StoreAccess::Write).expect("a new database opens")
}

fn at(text: &str) -> UtcMicros {
    UtcMicros::parse_utc(text).expect("a valid time")
}

/// An event as `EvtRender` writes it.
#[derive(Debug, Clone, Copy)]
struct Fixture<'fixture> {
    provider: &'fixture str,
    id: u32,
    level: u8,
    time: &'fixture str,
    record: u64,
    data: &'fixture str,
}

impl Fixture<'_> {
    fn xml(&self) -> String {
        let channel = match self.provider {
            "Windows Error Reporting" | "Application Error" | "Application Hang" => "Application",
            _ => "System",
        };
        format!(
            "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System>\
             <Provider Name='{}'/><EventID>{}</EventID><Version>0</Version>\
             <Level>{}</Level><TimeCreated SystemTime='{}'/>\
             <EventRecordID>{}</EventRecordID><Channel>{channel}</Channel></System>\
             <EventData>{}</EventData></Event>",
            self.provider, self.id, self.level, self.time, self.record, self.data
        )
    }

    fn captured(&self) -> CapturedEvent {
        let xml = self.xml();
        let record = EventRecord::from_xml(&xml, EventMessage::Text("A message.".to_owned()))
            .expect("the fixture reads as an event");
        CapturedEvent::new(record, xml, &NoMessages).expect("a captured kind")
    }
}

fn store_events(store: &mut Store, channel: &str, fixtures: &[Fixture<'_>]) -> Vec<i64> {
    let events: Vec<CapturedEvent> = fixtures.iter().map(Fixture::captured).collect();
    store
        .insert_events(channel, &events, Some("<BookmarkList/>"))
        .expect("events store")
}

fn kernel_started(start: &str) -> String {
    format!(
        "<Data Name='MajorVersion'>10</Data><Data Name='BuildVersion'>26100</Data>\
         <Data Name='StartTime'>{start}</Data>"
    )
}

/// Kernel-Power 41's fields, with `code` as its decimal `BugcheckCode` and the power button
/// fields given.
fn restart_fields(code: u32, parameter1: &str, button: &str, long_press: &str) -> String {
    format!(
        "<Data Name='BugcheckCode'>{code}</Data>\
         <Data Name='BugcheckParameter1'>{parameter1}</Data>\
         <Data Name='BugcheckParameter2'>0x0</Data><Data Name='BugcheckParameter3'>0x0</Data>\
         <Data Name='BugcheckParameter4'>0x0</Data><Data Name='SleepInProgress'>0</Data>\
         <Data Name='PowerButtonTimestamp'>{button}</Data><Data Name='BootAppStatus'>0</Data>\
         <Data Name='Checkpoint'>0</Data>\
         <Data Name='LongPowerButtonPressDetected'>{long_press}</Data>\
         <Data Name='WHEABootErrorCount'>0</Data>"
    )
}

/// `EventLog` 6008's binary data: the last-alive time as a local and a UTC `SYSTEMTIME`, both
/// given here as the UTC one.
fn dirty_binary(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> String {
    let one: Vec<String> = [year, month, 3, day, hour, minute, 0, 0]
        .iter()
        .map(|value| {
            let [low, high] = value.to_le_bytes();
            format!("{low:02X}{high:02X}")
        })
        .collect();
    one.concat().repeat(2)
}

/// Two boots: the previous one at 2026-12-01 08:00 and this one at 2026-12-01 12:00 UTC, with
/// `before` logged in between and `after` early in the second.
struct Timeline<'fixture> {
    before: &'fixture [Fixture<'fixture>],
    after: &'fixture [Fixture<'fixture>],
}

const PREVIOUS_BOOT: &str = "2026-12-01T08:00:00.0000000Z";
const BOOT: &str = "2026-12-01T12:00:00.0000000Z";

impl Timeline<'_> {
    fn store(&self, store: &mut Store) {
        let first = kernel_started(PREVIOUS_BOOT);
        let second = kernel_started(BOOT);
        let mut fixtures = vec![Fixture {
            provider: "Microsoft-Windows-Kernel-General",
            id: 12,
            level: 4,
            time: "2026-12-01T08:00:01.0000000Z",
            record: 1,
            data: &first,
        }];
        fixtures.extend_from_slice(self.before);
        fixtures.push(Fixture {
            provider: "Microsoft-Windows-Kernel-General",
            id: 12,
            level: 4,
            time: "2026-12-01T12:00:01.0000000Z",
            record: 100,
            data: &second,
        });
        fixtures.extend_from_slice(self.after);
        let mut by_channel: Vec<Fixture<'_>> = Vec::new();
        let mut application: Vec<Fixture<'_>> = Vec::new();
        for fixture in fixtures {
            if fixture.xml().contains("<Channel>Application</Channel>") {
                application.push(fixture);
            } else {
                by_channel.push(fixture);
            }
        }
        store_events(store, "System", &by_channel);
        store_events(store, "Application", &application);
    }
}

fn pass(recording: Option<RecordingEnd>, now: &str) -> BootPass {
    BootPass {
        recording,
        current_boot: Some(at(BOOT)),
        now: at(now),
    }
}

/// Classifies `timeline` an hour after the boot and returns the incidents.
fn classify(test: &str, timeline: &Timeline<'_>, recording: Option<RecordingEnd>) -> Vec<Incident> {
    let dir = scratch(test);
    let mut store = open(&dir);
    timeline.store(&mut store);
    store
        .classify_boots(&pass(recording, "2026-12-01T13:00:00Z"))
        .expect("the boots classify");
    let incidents = store.incidents(None).expect("incidents list");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
    incidents
}

const ZERO_RESTART: &str = "0";

fn restart(fields: &str) -> Fixture<'_> {
    Fixture {
        provider: "Microsoft-Windows-Kernel-Power",
        id: 41,
        level: 1,
        time: "2026-12-01T12:00:05.0000000Z",
        record: 101,
        data: fields,
    }
}

#[test]
fn a_clean_shutdown_is_no_incident() {
    let stopped = Fixture {
        provider: "Microsoft-Windows-Kernel-General",
        id: 13,
        level: 4,
        time: "2026-12-01T11:59:30.0000000Z",
        record: 50,
        data: "<Data Name='StopTime'>2026-12-01T11:59:30.0000000Z</Data>",
    };
    let status = Fixture {
        provider: "Microsoft-Windows-Kernel-Boot",
        id: 20,
        level: 4,
        time: "2026-12-01T12:00:02.0000000Z",
        record: 102,
        data: "<Data Name='LastShutdownGood'>true</Data><Data Name='LastBootGood'>true</Data>",
    };
    let incidents = classify(
        "clean",
        &Timeline {
            before: &[stopped],
            after: &[status],
        },
        None,
    );
    assert!(incidents.is_empty(), "{incidents:?}");
}

#[test]
fn a_bug_check_with_its_dump_is_one_incident_of_its_events() {
    let fields = restart_fields(26, "0x9696", ZERO_RESTART, "false");
    let written = Fixture {
        provider: "volmgr",
        id: 162,
        level: 4,
        time: "2026-12-01T12:00:04.0000000Z",
        record: 103,
        data: "<Data>\\Device\\HarddiskVolume3</Data>",
    };
    let bug_check = Fixture {
        provider: "Microsoft-Windows-WER-SystemErrorReporting",
        id: 1001,
        level: 2,
        time: "2026-12-01T12:00:20.0000000Z",
        record: 104,
        data: "<Data Name='param1'>0x0000001a (0x0000000000009696, 0xffffa500301857f0, \
               0x0000000000000000, 0x0000000000000000)</Data>\
               <Data Name='param2'>C:\\Windows\\MEMORY.DMP</Data>\
               <Data Name='param3'>00000000-0000-0000-0000-000000000001</Data>",
    };
    let incidents = classify(
        "with-dump",
        &Timeline {
            before: &[],
            after: &[restart(&fields), written, bug_check],
        },
        None,
    );
    let [incident] = incidents.as_slice() else {
        panic!("one incident for the crash: {incidents:?}");
    };
    assert_eq!(incident.class, IncidentClass::BugCheckWithDump, "class");
    assert_eq!(
        incident.count, 3,
        "Kernel-Power 41, volmgr 162 and BugCheck 1001 merge"
    );
    assert_eq!(
        incident.fingerprint.search, "BSOD 0x1A 0x9696",
        "the bug check's fingerprint"
    );
    assert!(
        incident
            .reasons
            .iter()
            .any(|reason| reason == "volmgr 162: the crash dump was written"),
        "{:?}",
        incident.reasons
    );
}

#[test]
fn a_bug_check_whose_dump_failed_has_no_dump() {
    let fields = restart_fields(80, "0xffff800000001000", ZERO_RESTART, "false");
    let failed = Fixture {
        provider: "volmgr",
        id: 161,
        level: 2,
        time: "2026-12-01T12:00:04.0000000Z",
        record: 103,
        data: "<Data>\\Device\\HarddiskVolume3</Data>",
    };
    let incidents = classify(
        "without-dump",
        &Timeline {
            before: &[],
            after: &[restart(&fields), failed],
        },
        None,
    );
    assert_eq!(
        incidents.first().map(|incident| incident.class),
        Some(IncidentClass::BugCheckWithoutDump),
        "{incidents:?}"
    );
}

#[test]
fn the_crash_key_and_the_power_button_bug_check_are_named() {
    for (code, class) in [
        (0xe2, IncidentClass::ManualCrash),
        (0x1c8, IncidentClass::PowerButtonBugCheck),
    ] {
        let fields = restart_fields(code, "0x0", ZERO_RESTART, "false");
        let incidents = classify(
            &format!("code-{code:x}"),
            &Timeline {
                before: &[],
                after: &[restart(&fields)],
            },
            None,
        );
        assert_eq!(
            incidents.first().map(|incident| incident.class),
            Some(class),
            "0x{code:X}: {incidents:?}"
        );
    }
}

#[test]
fn a_critical_thermal_event_before_the_restart_is_a_thermal_shutdown() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let thermal = Fixture {
        provider: "Microsoft-Windows-Kernel-Power",
        id: 86,
        level: 1,
        time: "2026-12-01T11:58:00.0000000Z",
        record: 60,
        data: "<Data Name='ThermalZoneDeviceInstance'>\\_TZ.TZ00</Data>",
    };
    let incidents = classify(
        "thermal",
        &Timeline {
            before: &[thermal],
            after: &[restart(&fields)],
        },
        None,
    );
    let incident = incidents.first().expect("an incident");
    assert_eq!(incident.class, IncidentClass::ThermalShutdown, "class");
    assert_eq!(incident.count, 2, "Kernel-Power 86 and 41");
}

#[test]
fn a_power_button_timestamp_is_a_held_button_at_that_time() {
    let fields = restart_fields(0, "0x0", "134399328753453568", "false");
    let incidents = classify(
        "button",
        &Timeline {
            before: &[],
            after: &[restart(&fields)],
        },
        None,
    );
    let incident = incidents.first().expect("an incident");
    assert_eq!(incident.class, IncidentClass::PowerButtonHold, "class");
    assert!(
        incident
            .summary
            .ends_with("Windows saw it at 2026-11-23 18:41:15.345 UTC"),
        "the FILETIME this machine logged on 2026-11-23: {}",
        incident.summary
    );
    assert_eq!(
        incident.fingerprint.search, "Kernel-Power 41 BugcheckCode 0 PowerButtonTimestamp",
        "the restart's fingerprint"
    );
}

#[test]
fn the_gap_from_the_last_sign_of_life_tells_a_sudden_stop_from_a_freeze() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let cases = [
        (
            dirty_binary(2026, 12, 1, 11, 59),
            IncidentClass::HardResetOrPowerLoss,
            "sudden",
        ),
        (
            dirty_binary(2026, 12, 1, 11, 54),
            IncidentClass::FreezeThenReset,
            "six minutes",
        ),
        (
            dirty_binary(2026, 12, 1, 9, 0),
            IncidentClass::HardResetOrPowerLoss,
            "three hours",
        ),
    ];
    for (binary, class, case) in cases {
        let data = format!("<Data>11:59:00 AM</Data><Binary>{binary}</Binary>");
        let dirty = Fixture {
            provider: "EventLog",
            id: 6008,
            level: 2,
            time: "2026-12-01T12:00:30.0000000Z",
            record: 105,
            data: &data,
        };
        let incidents = classify(
            &format!("gap-{class}").replace(' ', "-"),
            &Timeline {
                before: &[],
                after: &[restart(&fields), dirty],
            },
            None,
        );
        let incident = incidents.first().expect("an incident");
        assert_eq!(incident.class, class, "{case}: {:?}", incident.reasons);
        assert!(incident.gap.is_some(), "{case}: the gap is recorded");
    }
}

#[test]
fn the_ring_gives_the_gap_to_the_quarter_second() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let recording = RecordingEnd {
        last_sample: Some(at("2026-12-01T11:56:00.250Z")),
        stop: RecordingStop::Unclean,
    };
    let incidents = classify(
        "ring-gap",
        &Timeline {
            before: &[],
            after: &[restart(&fields)],
        },
        Some(recording),
    );
    let incident = incidents.first().expect("an incident");
    assert_eq!(
        incident.class,
        IncidentClass::FreezeThenReset,
        "{:?}",
        incident.reasons
    );
    assert_eq!(
        incident.gap,
        Some(Duration::from_millis(3 * 60_000 + 59_750)),
        "from the newest sample to the kernel's start"
    );
    assert_eq!(
        incident.first,
        at("2026-12-01T11:56:00.250Z"),
        "the incident is placed at the last sign of life"
    );
}

#[test]
fn a_killed_recorder_without_a_restart_is_its_own_incident() {
    let dir = scratch("killed");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    let recording = RecordingEnd {
        last_sample: Some(at("2026-12-01T12:30:00Z")),
        stop: RecordingStop::Unclean,
    };
    store
        .classify_boots(&pass(Some(recording), "2026-12-01T12:31:00Z"))
        .expect("classifies");
    store
        .classify_boots(&pass(Some(recording), "2026-12-01T12:31:05Z"))
        .expect("classifies again");
    let incidents = store.incidents(None).expect("lists");
    let [incident] = incidents.as_slice() else {
        panic!("one incident, however often the pass runs: {incidents:?}");
    };
    assert_eq!(incident.class, IncidentClass::RecorderStopped, "class");
    assert_eq!(
        incident.gap,
        Some(Duration::from_mins(1)),
        "until the restart"
    );
    let pending = store.pending_samples().expect("pending");
    assert_eq!(
        pending.first().map(|pending| pending.until),
        Some(at("2026-12-01T12:30:00Z")),
        "its samples are to be copied up to the last one"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn a_late_bug_check_event_updates_the_same_incident_until_the_boot_settles() {
    let dir = scratch("late");
    let mut store = open(&dir);
    let fields = restart_fields(26, "0x9696", ZERO_RESTART, "false");
    Timeline {
        before: &[],
        after: &[restart(&fields)],
    }
    .store(&mut store);
    store
        .classify_boots(&pass(None, "2026-12-01T12:01:00Z"))
        .expect("classifies");
    let early = store.incidents(None).expect("lists");
    assert_eq!(
        early.first().map(|incident| incident.class),
        Some(IncidentClass::BugCheckWithoutDump),
        "no dump is known yet"
    );
    store_events(
        &mut store,
        "System",
        &[Fixture {
            provider: "Microsoft-Windows-WER-SystemErrorReporting",
            id: 1001,
            level: 2,
            time: "2026-12-01T12:03:00.0000000Z",
            record: 110,
            data: "<Data Name='param1'>0x0000001a (0x0000000000009696, 0x0000000000000000, \
                   0x0000000000000000, 0x0000000000000000)</Data>",
        }],
    );
    store
        .classify_boots(&pass(None, "2026-12-01T12:04:00Z"))
        .expect("classifies again");
    let late = store.incidents(None).expect("lists");
    assert_eq!(late.len(), 1, "replaced, not added: {late:?}");
    assert_eq!(late[0].id, early[0].id, "the same incident");
    assert_eq!(
        late[0].class,
        IncidentClass::BugCheckWithDump,
        "now with its dump"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

/// A WHEA-Logger 19 at `time`, with its machine check in its own fields.
fn whea(time: &str, record: u64) -> Fixture<'_> {
    Fixture {
        provider: "Microsoft-Windows-WHEA-Logger",
        id: 19,
        level: 3,
        time,
        record,
        data: "<Data Name='ErrorSource'>1</Data><Data Name='ApicId'>7</Data>\
               <Data Name='MCABank'>0</Data><Data Name='MciStat'>0x9000004000010005</Data>",
    }
}

#[test]
fn a_storm_of_one_failure_is_one_incident_with_a_count() {
    let dir = scratch("storm");
    let mut store = open(&dir);
    let ids = store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T10:00:00.0000000Z", 1),
            whea("2026-12-01T10:01:00.0000000Z", 2),
            whea("2026-12-01T10:20:00.0000000Z", 3),
            whea("2026-12-01T13:00:00.0000000Z", 4),
        ],
    );
    let started = store
        .group_live_events(&ids, at("2026-12-01T13:00:01Z"))
        .expect("groups");
    assert_eq!(
        started.len(),
        2,
        "a repeat within 30 minutes joins; one 2.5 h later doesn't"
    );
    let incidents = store.incidents(None).expect("lists");
    let counts: Vec<u64> = incidents.iter().map(|incident| incident.count).collect();
    assert_eq!(counts, [3, 1], "counts");
    assert_eq!(
        incidents[0].last,
        at("2026-12-01T10:20:00Z"),
        "the incident's last event"
    );
    let pending = store.pending_samples().expect("pending");
    assert_eq!(
        pending.len(),
        1,
        "only the incident within the ring's reach gets samples copied"
    );

    let again = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T10:00:00.0000000Z", 1)],
    );
    assert!(again.is_empty(), "an event read twice is stored once");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn windows_error_reporting_logs_a_report_again_and_only_the_first_is_kept() {
    let dir = scratch("relog");
    let mut store = open(&dir);
    let report = |time, record| Fixture {
        provider: "Windows Error Reporting",
        id: 1001,
        level: 4,
        time,
        record,
        data: "<Data Name='EventName'>LiveKernelEvent</Data><Data Name='P1'>141</Data>\
               <Data Name='ReportId'>0a0a0a0a-1111-2222-3333-444444444444</Data>\
               <Data Name='ReportStatus'>2049</Data>",
    };
    let first = store_events(
        &mut store,
        "Application",
        &[report("2026-10-22T21:38:00.0000000Z", 10)],
    );
    let relogged = store_events(
        &mut store,
        "Application",
        &[
            report("2026-10-23T09:00:00.0000000Z", 11),
            report("2026-10-24T09:00:00.0000000Z", 12),
        ],
    );
    assert_eq!(first.len(), 1, "the first event of the report is kept");
    assert!(
        relogged.is_empty(),
        "re-logs of the same report are skipped"
    );
    assert!(
        store
            .knows_report("0a0a0a0a-1111-2222-3333-444444444444")
            .expect("looks up"),
        "the capture can skip formatting a re-log's message"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

fn snapshot(boot: &str, microcode: &str, bios: &str) -> SystemSnapshot {
    let mut snapshot = SystemSnapshot::new(at(boot).plus(Duration::from_mins(1)), Some(at(boot)));
    snapshot.set("cpu.signature", "906ED");
    snapshot.set("cpu.microcode", microcode);
    snapshot.set("bios.version", bios);
    snapshot
}

#[test]
fn the_grouping_key_takes_the_microcode_of_the_session_the_event_happened_in() {
    let dir = scratch("microcode");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    store
        .insert_snapshot(&snapshot(BOOT, "0x104", "F14a"))
        .expect("stores");
    let ids = store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T09:00:00.0000000Z", 20),
            whea("2026-12-01T12:10:00.0000000Z", 21),
        ],
    );
    store
        .group_live_events(&ids, at("2026-12-01T12:10:01Z"))
        .expect("groups");
    let incidents = store.incidents(None).expect("lists");
    let keys: Vec<&str> = incidents
        .iter()
        .map(|incident| incident.fingerprint.grouping_key.as_str())
        .collect();
    assert!(
        keys[0].ends_with("|cpu=unknown|microcode=unknown"),
        "before the snapshot's session, nothing is known: {}",
        keys[0]
    );
    assert!(
        keys[1].ends_with("|cpu=906ED|microcode=0x104"),
        "in the snapshot's session: {}",
        keys[1]
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn show_lists_what_changed_since_the_incident_before() {
    let dir = scratch("changes");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    store
        .insert_snapshot(&snapshot(PREVIOUS_BOOT, "0xf8", "F13"))
        .expect("stores");
    store
        .insert_snapshot(&snapshot(BOOT, "0x104", "F14a"))
        .expect("stores");
    let ids = store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T09:00:00.0000000Z", 30),
            whea("2026-12-01T12:10:00.0000000Z", 31),
        ],
    );
    store
        .group_live_events(&ids, at("2026-12-01T12:10:01Z"))
        .expect("groups");
    let incidents = store.incidents(None).expect("lists");
    let detail = store
        .detail(incidents[1].id)
        .expect("reads")
        .expect("exists");
    let changes = detail.changes.expect("an earlier incident has a snapshot");
    assert_eq!(
        changes.since, incidents[0].id,
        "compared with the incident before"
    );
    let keys: Vec<&str> = changes
        .changes
        .iter()
        .map(|change| change.key.as_str())
        .collect();
    assert_eq!(keys, ["bios.version", "cpu.microcode"], "what changed");
    assert_eq!(store.detail(9999).expect("reads"), None, "no such incident");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn copied_samples_come_back_with_their_channels() {
    let dir = scratch("samples");
    let mut store = open(&dir);
    let ids = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:10:00.0000000Z", 40)],
    );
    let started = store
        .group_live_events(&ids, at("2026-12-01T12:10:01Z"))
        .expect("groups");
    let catalog = Catalog {
        channels: vec![Channel::new(
            "cpu.package.power",
            Unit::Watts,
            "pdh",
            Prominence::Summary,
        )],
        sources: Vec::new(),
    };
    let frame = |seq: u64, value: f32| SampleFrame {
        seq,
        session: 3,
        sample: Sample {
            mono: MonoNanos::from_nanos(seq * 100_000_000),
            utc: at("2026-12-01T12:09:59Z").plus(Duration::from_millis(seq * 100)),
            readings: vec![SampleReading {
                channel: ChannelId::of_key("cpu.package.power"),
                value,
                age_ms: 12,
            }],
        },
    };
    let frames = [frame(1, 41.5), frame(2, 87.25)];
    store
        .attach_samples(started[0], Some(&catalog), &frames)
        .expect("stores");
    assert!(
        store.pending_samples().expect("pending").is_empty(),
        "the copy is done"
    );
    let detail = store.detail(started[0]).expect("reads").expect("exists");
    assert_eq!(detail.frames, frames, "the frames");
    assert_eq!(detail.catalog, Some(catalog), "the channels");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn history_older_than_a_year_is_deleted() {
    let dir = scratch("retention");
    let mut store = open(&dir);
    let ids = store_events(
        &mut store,
        "System",
        &[
            whea("2025-06-01T10:00:00.0000000Z", 50),
            whea("2026-11-01T10:00:00.0000000Z", 51),
        ],
    );
    store
        .group_live_events(&ids, at("2026-12-01T00:00:00Z"))
        .expect("groups");
    let deleted = store.prune(at("2026-12-01T00:00:00Z")).expect("prunes");
    assert_eq!(deleted, 1, "the incident from 2025-06 goes");
    let incidents = store.incidents(None).expect("lists");
    assert_eq!(incidents.len(), 1, "the recent one stays");
    let detail = store
        .detail(incidents[0].id)
        .expect("reads")
        .expect("exists");
    assert_eq!(detail.events.len(), 1, "with its event");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn the_schema_upgrades_step_by_step_and_refuses_what_it_doesnt_know() {
    let dir = scratch("schema");
    let path = dir.join("blackbox.db");
    let store = Store::open(&path, StoreAccess::Write).expect("creates");
    assert_eq!(store.schema_version().expect("reads"), 1, "version 1");
    drop(store);
    let v1 = super::store::SCHEMA_V1;
    let upgraded = Store::open_with(
        &path,
        StoreAccess::Write,
        &[v1, "CREATE TABLE later (value INTEGER) STRICT;"],
    )
    .expect("upgrades");
    assert_eq!(upgraded.schema_version().expect("reads"), 2, "version 2");
    drop(upgraded);
    assert!(
        matches!(
            Store::open(&path, StoreAccess::Write),
            Err(StoreError::NewerSchema {
                found: 2,
                supported: 1
            })
        ),
        "a database from a newer blackbox is refused, not changed"
    );
    assert!(
        matches!(
            Store::open_with(&path, StoreAccess::Read, &[v1, "SELECT 1;", "SELECT 1;"]),
            Err(StoreError::OlderSchema {
                found: 2,
                supported: 3
            })
        ),
        "a reader doesn't upgrade"
    );
    assert!(
        matches!(
            Store::open(&dir.join("missing.db"), StoreAccess::Read),
            Err(StoreError::Missing { .. })
        ),
        "a reader doesn't create one"
    );
    assert!(!dir.join("missing.db").exists(), "nothing was created");
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn the_report_shows_a_minute_of_samples_one_row_a_second() {
    let dir = scratch("report");
    let mut store = open(&dir);
    let ids = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:10:00.0000000Z", 60)],
    );
    let started = store
        .group_live_events(&ids, at("2026-12-01T12:10:01Z"))
        .expect("groups");
    let catalog = Catalog {
        channels: vec![Channel::new(
            "cpu.package.power",
            Unit::Watts,
            "pdh",
            Prominence::Summary,
        )],
        sources: Vec::new(),
    };
    let frames: Vec<SampleFrame> = (0..3000_u32)
        .map(|index| SampleFrame {
            seq: u64::from(index),
            session: 1,
            sample: Sample {
                mono: MonoNanos::from_nanos(u64::from(index) * 100_000_000),
                utc: at("2026-12-01T12:05:00Z").plus(Duration::from_millis(u64::from(index) * 100)),
                readings: vec![SampleReading {
                    channel: ChannelId::of_key("cpu.package.power"),
                    value: 40.0,
                    age_ms: 0,
                }],
            },
        })
        .collect();
    store
        .attach_samples(started[0], Some(&catalog), &frames)
        .expect("stores");
    let detail = store.detail(started[0]).expect("reads").expect("exists");
    let text = IncidentReport {
        detail: &detail,
        zone: &UtcOffset::UTC,
    }
    .to_string();
    assert!(text.starts_with("Incident #1: hardware error\n"), "{text}");
    assert!(
        text.contains("\nWhy this class:\n  - Microsoft-Windows-WHEA-Logger 19 at "),
        "{text}"
    );
    assert!(
        text.contains("System snapshot: none; the recorder didn't run in that Windows session."),
        "{text}"
    );
    let rows = text
        .lines()
        .skip_while(|line| !line.starts_with("The last 60 s before it"))
        .filter(|line| line.contains("40.0"))
        .count();
    assert_eq!(rows, 61, "a row a second over a minute, both ends included");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}
