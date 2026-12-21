//! Tests of the store, the boot classifier and the grouping, against temporary databases.
//!
//! The events are shaped like the ones this machine logged, with their `Computer` and
//! `Security` parts left out; the field values are made up or are public constants, such as
//! bug check codes and a power button timestamp.

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process, thread};

use rusqlite::{Connection, ffi};

use crate::channel::{Channel, ChannelId, Prominence};
use crate::decode::{EventMessage, EventRecord, NoMessages};
use crate::doctor::LastBugCheck;
use crate::dumps::{ArchiveKind, NewArchivedFile};
use crate::incidents::{
    BootPass, CapturedEvent, Incident, IncidentClass, IncidentReport, Store, StoreAccess,
    StoreError, SystemSnapshot,
};
use crate::mono_nanos::MonoNanos;
use crate::ring::{Catalog, SessionEnd};
use crate::sample::{Sample, SampleFrame, SampleReading};
use crate::tail_table::TailOptions;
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

/// When the tests' events are stored.
const NOW: &str = "2026-12-01T13:00:00Z";

/// Stores `fixtures` at [`NOW`] and returns the incidents they started.
fn store_events(store: &mut Store, channel: &str, fixtures: &[Fixture<'_>]) -> Vec<i64> {
    let events: Vec<CapturedEvent> = fixtures.iter().map(Fixture::captured).collect();
    store
        .insert_events(channel, &events, Some("<BookmarkList/>"), at(NOW))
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

fn pass(recording: Option<SessionEnd>, now: &str) -> BootPass {
    BootPass {
        recording,
        current_boot: Some(at(BOOT)),
        now: at(now),
    }
}

/// Classifies `timeline` an hour after the boot and returns the incidents.
fn classify(test: &str, timeline: &Timeline<'_>, recording: Option<SessionEnd>) -> Vec<Incident> {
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

/// `BugCheck` 1001's `param2` names the `MEMORY.DMP` it read, which links whenever Windows wrote
/// it; a small dump no event names links to the bug check whose next boot started at most 30
/// minutes before Windows wrote it.
#[test]
fn a_bug_checks_dumps_link_by_param2_and_by_the_boot_they_follow() {
    let dir = scratch("dump-links");
    let mut store = open(&dir);
    let fields = restart_fields(26, "0x9696", ZERO_RESTART, "false");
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
    Timeline {
        before: &[],
        after: &[restart(&fields), bug_check],
    }
    .store(&mut store);
    store
        .classify_boots(&pass(None, NOW))
        .expect("the boots classify");
    let incidents = store.incidents(None).expect("incidents list");
    let [incident] = incidents.as_slice() else {
        panic!("one incident for the crash: {incidents:?}");
    };
    let files = [
        (
            ArchiveKind::MemoryDump,
            r"C:\Windows\MEMORY.DMP",
            "2026-12-01T09:00:00Z",
        ),
        (
            ArchiveKind::Minidump,
            r"C:\Windows\Minidump\120126-1.dmp",
            "2026-12-01T12:10:00Z",
        ),
        (
            ArchiveKind::Minidump,
            r"C:\Windows\Minidump\120126-2.dmp",
            "2026-12-01T12:31:00Z",
        ),
        (
            ArchiveKind::Minidump,
            r"C:\Windows\Minidump\120126-0.dmp",
            "2026-12-01T11:59:00Z",
        ),
        (
            ArchiveKind::LiveKernelDump,
            r"C:\Windows\LiveKernelReports\a.dmp",
            "2026-12-01T12:10:00Z",
        ),
    ];
    for (index, (kind, source, modified)) in files.into_iter().enumerate() {
        store
            .record_archived(
                &NewArchivedFile {
                    kind,
                    source: source.to_owned(),
                    stored: None,
                    size: 10,
                    modified: at(modified),
                    hash: format!("{index:064}"),
                    hashed_bytes: None,
                    note: None,
                },
                at(NOW),
            )
            .expect("records");
    }
    store.link_archived_files().expect("links");
    let linked: Vec<String> = store
        .incident_files(incident.id)
        .expect("reads")
        .into_iter()
        .map(|file| file.source)
        .collect();
    assert_eq!(
        linked,
        vec![
            r"C:\Windows\Minidump\120126-1.dmp",
            r"C:\Windows\MEMORY.DMP"
        ],
        "the small dump written 10 minutes after the boot, and MEMORY.DMP by param2; not one \
         written 31 minutes after or before the boot, nor a live dump"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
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

/// The crash key's bug check on the machine this was built on: Windows stopped writing
/// `MEMORY.DMP` at 40% and logged volmgr 161 at the next boot, and `show` listed the cut-off file
/// as if it were whole.
#[test]
fn a_crash_key_dump_that_failed_is_marked_incomplete() {
    let dir = scratch("manual-dump-failed");
    let mut store = open(&dir);
    let fields = restart_fields(0xe2, "0x0", ZERO_RESTART, "false");
    let failed = Fixture {
        provider: "volmgr",
        id: 161,
        level: 2,
        time: "2026-12-01T12:00:04.0000000Z",
        record: 103,
        data: "<Data>\\Device\\HarddiskVolume3</Data><Data>0x00000052</Data>",
    };
    let bug_check = Fixture {
        provider: "Microsoft-Windows-WER-SystemErrorReporting",
        id: 1001,
        level: 2,
        time: "2026-12-01T12:00:20.0000000Z",
        record: 104,
        data: "<Data Name='param1'>0x000000e2 (0x0000000000000000, 0x0000000000000000, \
               0x0000000000000000, 0x0000000000000000)</Data>\
               <Data Name='param2'>C:\\Windows\\MEMORY.DMP</Data>\
               <Data Name='param3'>00000000-0000-0000-0000-000000000002</Data>",
    };
    Timeline {
        before: &[],
        after: &[restart(&fields), failed, bug_check],
    }
    .store(&mut store);
    store
        .classify_boots(&pass(None, NOW))
        .expect("the boots classify");
    let incidents = store.incidents(None).expect("incidents list");
    let [incident] = incidents.as_slice() else {
        panic!("one incident for the crash: {incidents:?}");
    };
    assert_eq!(incident.class, IncidentClass::ManualCrash, "{incident:?}");
    assert!(incident.class.is_bug_check(), "the crash key bug checks");
    store
        .record_archived(
            &NewArchivedFile {
                kind: ArchiveKind::MemoryDump,
                source: r"C:\Windows\MEMORY.DMP".to_owned(),
                stored: None,
                size: 10,
                modified: at("2026-12-01T12:00:06Z"),
                hash: format!("{:064}", 7),
                hashed_bytes: Some(64 << 20),
                note: None,
            },
            at(NOW),
        )
        .expect("records");
    store.link_archived_files().expect("links");
    let detail = store.detail(incident.id).expect("reads").expect("exists");
    let text = IncidentReport {
        detail: &detail,
        zone: &UtcOffset::UTC,
        sample_options: &TailOptions::default(),
    }
    .to_string();
    assert!(
        text.contains("  MEMORY.DMP C:\\Windows\\MEMORY.DMP")
            && text.contains("    Incomplete: volmgr 161 says Windows couldn't finish writing it"),
        "{text}"
    );
    assert_eq!(
        LastBugCheck::of(&detail),
        LastBugCheck::Seen {
            incident: incident.id,
            dump_failed: Some(format!(
                "volmgr 161: {}",
                detail
                    .events
                    .iter()
                    .find(|event| event.record.event_id == 161)
                    .map_or_default(|event| event.summary.clone())
            )),
        },
        "doctor's last dump check reads the same event"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn a_written_dump_outweighs_a_dump_setup_failure() {
    let fields = restart_fields(26, "0x9696", ZERO_RESTART, "false");
    let dump_event = |id, record| Fixture {
        provider: "volmgr",
        id,
        level: 2,
        time: "2026-12-01T12:00:04.0000000Z",
        record,
        data: "<Data>\\Device\\HarddiskVolume3</Data>",
    };
    let incidents = classify(
        "written-over-failed",
        &Timeline {
            before: &[],
            after: &[restart(&fields), dump_event(46, 103), dump_event(162, 104)],
        },
        None,
    );
    assert_eq!(
        incidents.first().map(|incident| incident.class),
        Some(IncidentClass::BugCheckWithDump),
        "volmgr 162 proves the dump was written: {incidents:?}"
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
fn a_critical_thermal_event_logged_after_the_boot_is_a_thermal_shutdown() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let thermal = Fixture {
        provider: "Microsoft-Windows-Kernel-Power",
        id: 86,
        level: 1,
        time: "2026-12-01T12:00:10.0000000Z",
        record: 106,
        data: "<Data Name='ThermalZoneDeviceInstance'>\\_TZ.TZ00</Data>",
    };
    let stopped = |provider, id| Fixture {
        provider,
        id,
        level: 4,
        time: "2026-12-01T11:59:30.0000000Z",
        record: 50,
        data: "",
    };
    let cases = [
        (
            "kernel-stopped",
            vec![stopped("Microsoft-Windows-Kernel-General", 13)],
            vec![thermal],
        ),
        (
            "log-stopped",
            vec![stopped("EventLog", 6006)],
            vec![thermal],
        ),
        ("nothing-else", vec![], vec![thermal]),
        ("restart", vec![], vec![restart(&fields), thermal]),
    ];
    for (case, before, after) in cases {
        let incidents = classify(
            &format!("thermal-after-{case}"),
            &Timeline {
                before: &before,
                after: &after,
            },
            None,
        );
        assert_eq!(
            incidents.first().map(|incident| incident.class),
            Some(IncidentClass::ThermalShutdown),
            "{case}: {incidents:?}"
        );
    }
}

#[test]
fn a_thermal_event_about_the_session_before_doesnt_end_the_next_one() {
    let thermal = Fixture {
        provider: "Microsoft-Windows-Kernel-Power",
        id: 86,
        level: 1,
        time: "2026-12-01T08:00:10.0000000Z",
        record: 2,
        data: "<Data Name='ThermalZoneDeviceInstance'>\\_TZ.TZ00</Data>",
    };
    let stopped = Fixture {
        provider: "Microsoft-Windows-Kernel-General",
        id: 13,
        level: 4,
        time: "2026-12-01T11:59:30.0000000Z",
        record: 50,
        data: "",
    };
    let incidents = classify(
        "thermal-previous",
        &Timeline {
            before: &[thermal, stopped],
            after: &[],
        },
        None,
    );
    let [incident] = incidents.as_slice() else {
        panic!("only the session the event is about: {incidents:?}");
    };
    assert_eq!(incident.class, IncidentClass::ThermalShutdown, "class");
    assert_eq!(incident.boot, Some(at(PREVIOUS_BOOT)), "the first boot's");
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
fn windows_alive_stamp_tells_a_sudden_stop_but_not_a_silence() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let cases = [
        (
            dirty_binary(2026, 12, 1, 11, 59),
            IncidentClass::HardResetOrPowerLoss,
            "sudden",
        ),
        (
            dirty_binary(2026, 12, 1, 11, 54),
            IncidentClass::HardResetOrPowerLoss,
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
        if case == "six minutes" {
            assert_eq!(
                incident.summary, "Stopped with no bug check or button press",
                "{case}: the stamp's gap isn't claimed as a silence"
            );
            assert!(
                incident
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("a freeze can't be told from a sudden stop")),
                "{case}: {:?}",
                incident.reasons
            );
        }
    }
}

/// `EventLog` 6008 six minutes after the last-alive stamp, logged early in the boot.
fn dirty_six_minutes() -> String {
    format!(
        "<Data>11:54:00 AM</Data><Binary>{}</Binary>",
        dirty_binary(2026, 12, 1, 11, 54)
    )
}

fn dirty(data: &str) -> Fixture<'_> {
    Fixture {
        provider: "EventLog",
        id: 6008,
        level: 2,
        time: "2026-12-01T12:00:30.0000000Z",
        record: 105,
        data,
    }
}

#[test]
fn a_re_logged_blue_screen_report_is_no_bug_check() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let data = dirty_six_minutes();
    let report = Fixture {
        provider: "Windows Error Reporting",
        id: 1001,
        level: 4,
        time: "2026-12-01T12:00:40.0000000Z",
        record: 107,
        data: "<Data Name='EventName'>BlueScreen</Data><Data Name='P1'>1a</Data>\
               <Data Name='P2'>9696</Data><Data Name='P3'>0</Data>\
               <Data Name='P4'>0</Data><Data Name='P5'>0</Data>\
               <Data Name='ReportId'>55555555-6666-7777-8888-999999999999</Data>",
    };
    let incidents = classify(
        "relogged-report",
        &Timeline {
            before: &[],
            after: &[restart(&fields), dirty(&data), report],
        },
        None,
    );
    let incident = incidents.first().expect("an incident");
    assert_eq!(
        incident.class,
        IncidentClass::HardResetOrPowerLoss,
        "not a bug check: {:?}",
        incident.reasons
    );
}

#[test]
fn sleep_in_progress_says_the_gap_includes_time_asleep() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false").replace(
        "<Data Name='SleepInProgress'>0</Data>",
        "<Data Name='SleepInProgress'>4</Data>",
    );
    let data = dirty_six_minutes();
    let incidents = classify(
        "asleep",
        &Timeline {
            before: &[],
            after: &[restart(&fields), dirty(&data)],
        },
        None,
    );
    let incident = incidents.first().expect("an incident");
    assert!(
        incident.summary.ends_with("; the gap includes time asleep"),
        "{}",
        incident.summary
    );
}

#[test]
fn the_ring_gives_the_gap_to_the_quarter_second() {
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let recording = SessionEnd::Unclean {
        last_alive: Some(at("2026-12-01T11:56:00.250Z")),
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
        IncidentClass::SilentThenReset,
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
    let recording = SessionEnd::Unclean {
        last_alive: Some(at("2026-12-01T12:30:00Z")),
    };
    let first = store
        .classify_boots(&pass(Some(recording), "2026-12-01T12:31:00Z"))
        .expect("classifies");
    let again = store
        .classify_boots(&pass(Some(recording), "2026-12-01T12:31:05Z"))
        .expect("classifies again");
    assert_eq!(first.len(), 1, "the first pass makes the incident");
    assert!(again.is_empty(), "a later pass reports it as nothing new");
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
    let started = store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T10:00:00.0000000Z", 1),
            whea("2026-12-01T10:01:00.0000000Z", 2),
            whea("2026-12-01T10:20:00.0000000Z", 3),
            whea("2026-12-01T13:00:00.0000000Z", 4),
        ],
    );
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
    assert!(again.is_empty(), "an event read twice starts nothing");
    let counts: Vec<u64> = store
        .incidents(None)
        .expect("lists")
        .iter()
        .map(|incident| incident.count)
        .collect();
    assert_eq!(counts, [3, 1], "and is stored and counted once");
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
    assert_eq!(
        first.len(),
        1,
        "the first event of the report is kept, as an incident"
    );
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
    store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T09:00:00.0000000Z", 20),
            whea("2026-12-01T12:10:00.0000000Z", 21),
        ],
    );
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
fn an_event_takes_the_snapshot_of_the_recorder_session_it_happened_in() {
    let dir = scratch("recorder-sessions");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    let boot = at(BOOT);
    for (taken, boot_jitter, microcode) in [(1, 3, "0x1"), (30, 0, "0x2"), (60, 1, "0x3")] {
        let mut snapshot = SystemSnapshot::new(
            boot.plus(Duration::from_mins(taken)),
            Some(boot.plus(Duration::from_millis(boot_jitter))),
        );
        snapshot.set("cpu.signature", "906ED");
        snapshot.set("cpu.microcode", microcode);
        store.insert_snapshot(&snapshot).expect("stores");
    }
    store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:45:00.0000000Z", 20)],
    );
    let incidents = store.incidents(None).expect("lists");
    let key = &incidents
        .first()
        .expect("an incident")
        .fingerprint
        .grouping_key;
    assert!(
        key.ends_with("|microcode=0x2"),
        "the snapshot of the recorder start before the event, whatever the boot times' jitter: \
         {key}"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn boots_minutes_apart_keep_their_own_snapshots() {
    let dir = scratch("close-boots");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    let boot = at(BOOT);
    let reboot = boot.plus(Duration::from_mins(4));
    for (taken, booted, microcode) in [
        (boot.plus(Duration::from_mins(1)), boot, "0x1"),
        (reboot.plus(Duration::from_mins(2)), reboot, "0x2"),
    ] {
        let mut snapshot = SystemSnapshot::new(taken, Some(booted));
        snapshot.set("cpu.signature", "906ED");
        snapshot.set("cpu.microcode", microcode);
        store.insert_snapshot(&snapshot).expect("stores");
    }
    store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T11:59:00.0000000Z", 20),
            whea("2026-12-01T12:04:30.0000000Z", 21),
        ],
    );
    let incidents = store.incidents(None).expect("lists");
    let keys: Vec<&str> = incidents
        .iter()
        .map(|incident| incident.fingerprint.grouping_key.as_str())
        .collect();
    assert!(
        keys[0].ends_with("|microcode=0x1") || keys[0].ends_with("|microcode=unknown"),
        "a minute before a boot is the session before it, never the next one: {}",
        keys[0]
    );
    assert!(
        !keys[0].ends_with("|microcode=0x2"),
        "never the session after: {}",
        keys[0]
    );
    assert!(
        keys[1].ends_with("|microcode=0x2"),
        "early in a boot that came 4 minutes after the last, before its own snapshot: {}",
        keys[1]
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

/// Stores a snapshot taken at `taken` that read its boot as `boot`, with `microcode`.
fn store_snapshot(store: &mut Store, taken: UtcMicros, boot: UtcMicros, microcode: &str) {
    let mut snapshot = SystemSnapshot::new(taken, Some(boot));
    snapshot.set("cpu.signature", "906ED");
    snapshot.set("cpu.microcode", microcode);
    store.insert_snapshot(&snapshot).expect("stores");
}

/// The microcode each incident's grouping key took, oldest incident first.
fn microcodes(store: &Store) -> Vec<String> {
    store
        .incidents(None)
        .expect("lists")
        .iter()
        .map(|incident| {
            let key = &incident.fingerprint.grouping_key;
            key.rsplit_once("|microcode=")
                .map_or_else(|| key.clone(), |(_, microcode)| microcode.to_owned())
        })
        .collect()
}

#[test]
fn a_snapshot_whose_boot_time_drifted_still_belongs_to_its_boot() {
    for drift in [Duration::from_secs(30), Duration::from_mins(2)] {
        let dir = scratch(&format!("drift-{}", drift.as_secs()));
        let mut store = open(&dir);
        Timeline {
            before: &[],
            after: &[],
        }
        .store(&mut store);
        store_snapshot(
            &mut store,
            at(PREVIOUS_BOOT).plus(Duration::from_mins(1)),
            at(PREVIOUS_BOOT).minus(drift),
            "0x1",
        );
        store_snapshot(
            &mut store,
            at(BOOT).plus(Duration::from_mins(30)),
            at(BOOT).minus(drift),
            "0x2",
        );
        store_events(
            &mut store,
            "System",
            &[
                whea("2026-12-01T09:00:00.0000000Z", 20),
                whea("2026-12-01T12:45:00.0000000Z", 21),
            ],
        );
        assert_eq!(
            microcodes(&store),
            ["0x1", "0x2"],
            "a recorder started weeks into a boot reads its boot {drift:?} early, and its \
             snapshot is still that boot's"
        );
        drop(store);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}

#[test]
fn boots_a_minute_apart_keep_their_own_snapshots() {
    let dir = scratch("minute-boots");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    let reboot_start = kernel_started("2026-12-01T12:00:56.0000000Z");
    store_events(
        &mut store,
        "System",
        &[Fixture {
            provider: "Microsoft-Windows-Kernel-General",
            id: 12,
            level: 4,
            time: "2026-12-01T12:01:05.0000000Z",
            record: 102,
            data: &reboot_start,
        }],
    );
    let boot = at(BOOT);
    let reboot = boot.plus(Duration::from_secs(56));
    store_snapshot(&mut store, boot.plus(Duration::from_secs(30)), boot, "0x1");
    store_snapshot(
        &mut store,
        reboot.plus(Duration::from_secs(44)),
        reboot,
        "0x2",
    );
    store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T12:00:45.0000000Z", 20),
            whea("2026-12-01T12:01:00.0000000Z", 21),
        ],
    );
    assert_eq!(
        microcodes(&store),
        ["0x1", "0x2"],
        "56 s apart, each boot keeps its own snapshot, the second from its kernel's start, \
         before its Kernel-General 12 was logged"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn an_event_a_minute_before_a_boot_never_takes_the_next_sessions_snapshot() {
    let dir = scratch("before-boot");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    store_snapshot(
        &mut store,
        at(PREVIOUS_BOOT).plus(Duration::from_mins(1)),
        at(PREVIOUS_BOOT),
        "0x1",
    );
    store_snapshot(
        &mut store,
        at(BOOT).plus(Duration::from_mins(30)),
        at(BOOT).minus(Duration::from_secs(90)),
        "0x2",
    );
    store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T11:59:00.0000000Z", 20)],
    );
    assert_eq!(
        microcodes(&store),
        ["0x1"],
        "the next boot's snapshot read its boot 90 s early, before the event, and is still not \
         the event's"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn without_kernel_started_events_snapshots_match_by_their_boot_time() {
    let dir = scratch("no-boot-events");
    let mut store = open(&dir);
    let boot = at(BOOT);
    store_snapshot(
        &mut store,
        at(PREVIOUS_BOOT).plus(Duration::from_mins(1)),
        at(PREVIOUS_BOOT),
        "0x1",
    );
    store_snapshot(&mut store, boot.plus(Duration::from_mins(1)), boot, "0x2");
    store_snapshot(
        &mut store,
        boot.plus(Duration::from_mins(30)),
        boot.plus(Duration::from_millis(2)),
        "0x3",
    );
    store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T07:59:00.0000000Z", 20),
            whea("2026-12-01T11:59:00.0000000Z", 21),
            whea("2026-12-01T12:10:00.0000000Z", 22),
            whea("2026-12-01T12:45:00.0000000Z", 23),
        ],
    );
    assert_eq!(
        microcodes(&store),
        ["unknown", "0x1", "0x2", "0x3"],
        "with the event log's boots missing, the snapshots' own boot times bound the sessions"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn a_reader_meeting_an_unfinished_write_is_told_to_start_the_recorder() {
    let error = StoreError::sqlite("listing incidents")(rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_READONLY_ROLLBACK),
        None,
    ));
    assert!(
        matches!(error, StoreError::Interrupted),
        "a hot journal only a writer can roll back: {error}"
    );
    assert!(
        error.to_string().contains("start it (or the service)"),
        "{error}"
    );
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
    store_events(
        &mut store,
        "System",
        &[
            whea("2026-12-01T09:00:00.0000000Z", 30),
            whea("2026-12-01T12:10:00.0000000Z", 31),
        ],
    );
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
    let started = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:10:00.0000000Z", 40)],
    );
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
    store_events(
        &mut store,
        "System",
        &[
            whea("2025-06-01T10:00:00.0000000Z", 50),
            whea("2026-11-01T10:00:00.0000000Z", 51),
        ],
    );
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
fn the_schema_is_created_once_and_a_reader_refuses_what_it_doesnt_know() {
    let dir = scratch("schema");
    let path = dir.join("blackbox.db");
    let store = Store::open(&path, StoreAccess::Write).expect("creates");
    assert_eq!(store.schema_version().expect("reads"), 3, "version 3");
    drop(store);
    assert!(
        Store::open(&path, StoreAccess::Read).is_ok(),
        "a reader opens what the recorder created"
    );
    let newer = dir.join("newer.db");
    Connection::open(&newer)
        .and_then(|connection| connection.pragma_update(None, "user_version", 4))
        .expect("a database from a newer blackbox");
    assert!(
        matches!(
            Store::open(&newer, StoreAccess::Write),
            Err(StoreError::NewerSchema {
                found: 4,
                supported: 3
            })
        ),
        "a database from a newer blackbox is refused, not changed"
    );
    let empty = dir.join("empty.db");
    fs::write(&empty, b"").expect("an empty file");
    assert!(
        matches!(
            Store::open(&empty, StoreAccess::Read),
            Err(StoreError::Missing { .. })
        ),
        "a reader doesn't create the schema"
    );
    assert!(
        matches!(
            Store::open(&dir.join("missing.db"), StoreAccess::Read),
            Err(StoreError::Missing { .. })
        ),
        "a reader doesn't create a database"
    );
    assert!(!dir.join("missing.db").exists(), "nothing was created");
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn the_report_shows_a_minute_of_samples_one_row_a_second() {
    let dir = scratch("report");
    let mut store = open(&dir);
    let started = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:10:00.0000000Z", 60)],
    );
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
        sample_options: &TailOptions::default(),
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

#[test]
fn an_event_is_in_its_incident_as_soon_as_it_is_stored() {
    let dir = scratch("atomic");
    let mut store = open(&dir);
    let started = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:50:00.0000000Z", 70)],
    );
    drop(store);
    let reader =
        Store::open(&dir.join("blackbox.db"), StoreAccess::Read).expect("a reader opens it");
    let incidents: Vec<i64> = reader
        .incidents(None)
        .expect("lists")
        .iter()
        .map(|incident| incident.id)
        .collect();
    assert_eq!(
        incidents, started,
        "nothing else runs between the insert's commit and its incident"
    );
    let detail = reader.detail(started[0]).expect("reads").expect("exists");
    assert_eq!(detail.events.len(), 1, "with its event");
    drop(reader);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn a_program_crash_or_hang_gets_no_samples_copied() {
    let dir = scratch("app-samples");
    let mut store = open(&dir);
    let hardware = store_events(
        &mut store,
        "System",
        &[whea("2026-12-01T12:50:00.0000000Z", 80)],
    );
    let programs = store_events(
        &mut store,
        "Application",
        &[
            Fixture {
                provider: "Application Error",
                id: 1000,
                level: 2,
                time: "2026-12-01T12:50:00.0000000Z",
                record: 81,
                data: "<Data Name='AppName'>example.exe</Data>\
                       <Data Name='ExceptionCode'>c0000005</Data>",
            },
            Fixture {
                provider: "Application Hang",
                id: 1002,
                level: 2,
                time: "2026-12-01T12:50:00.0000000Z",
                record: 82,
                data: "<Data Name='AppName'>example.exe</Data>",
            },
        ],
    );
    assert_eq!(programs.len(), 2, "a crash and a hang: {programs:?}");
    let pending: Vec<i64> = store
        .pending_samples()
        .expect("pending")
        .iter()
        .map(|pending| pending.incident)
        .collect();
    assert_eq!(
        pending, hardware,
        "only the hardware error's samples are copied"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

/// The version 1 schema as the released blackbox created it, with one incident, for the
/// migration test.
const VERSION_1_DATABASE: &str = "CREATE TABLE incidents (
        id INTEGER PRIMARY KEY, class TEXT NOT NULL, first_us INTEGER NOT NULL,
        last_us INTEGER NOT NULL, count INTEGER NOT NULL, summary TEXT NOT NULL,
        search TEXT NOT NULL, grouping_key TEXT NOT NULL, reasons TEXT NOT NULL,
        origin TEXT UNIQUE, boot_us INTEGER, gap_us INTEGER, snapshot_id INTEGER,
        samples_until_us INTEGER
    ) STRICT;
    INSERT INTO incidents (class, first_us, last_us, count, summary, search, grouping_key,
        reasons) VALUES ('hardware_error', 1, 1, 1, 'A summary', 'Search', 'key', 'why');
    CREATE TABLE boots (boot_us INTEGER PRIMARY KEY, settled INTEGER NOT NULL) STRICT;
    INSERT INTO boots (boot_us, settled) VALUES (1, 1);
    PRAGMA user_version = 1;";

#[test]
fn a_version_1_database_gains_the_archive_for_a_writer_and_stays_for_a_reader() {
    let dir = scratch("migration");
    let path = dir.join("blackbox.db");
    Connection::open(&path)
        .and_then(|connection| connection.execute_batch(VERSION_1_DATABASE))
        .expect("a version 1 database");
    let reader = Store::open(&path, StoreAccess::Read).expect("a reader opens version 1");
    assert_eq!(reader.schema_version().expect("reads"), 1, "unchanged");
    assert_eq!(
        reader.incident_files(1).expect("reads").len(),
        0,
        "no archive yet"
    );
    assert!(
        matches!(reader.pending_analyses(), Err(StoreError::NoArchive)),
        "the archive's queries say why they can't run"
    );
    drop(reader);
    let writer = Store::open(&path, StoreAccess::Write).expect("a writer migrates");
    assert_eq!(writer.schema_version().expect("reads"), 3, "version 3");
    assert_eq!(
        writer.incidents(None).expect("lists").len(),
        1,
        "the incident stays"
    );
    assert!(
        writer.pending_analyses().expect("reads").is_empty(),
        "the archive is empty"
    );
    drop(writer);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn a_write_waits_for_another_connections_write_to_finish() {
    let dir = scratch("busy");
    let mut store = open(&dir);
    let holder = Connection::open(dir.join("blackbox.db")).expect("a second connection");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the second connection takes the write lock");
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        holder
            .execute_batch("COMMIT")
            .expect("the second connection commits");
    });
    let events = [whea("2026-12-01T10:00:00.0000000Z", 1).captured()];
    let stored = store.insert_events("System", &events, None, at(NOW));
    release.join().expect("the second connection's thread ends");
    assert_eq!(
        stored
            .expect("the events store once the other write ends")
            .len(),
        1,
        "one incident"
    );
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn unreadable_recorder_evidence_is_not_a_missing_recording() {
    let dir = scratch("bad-boot-end");
    let mut store = open(&dir);
    Timeline {
        before: &[],
        after: &[],
    }
    .store(&mut store);
    for end in ["unknown", "clean"] {
        store
            .connection
            .execute(
                "INSERT OR REPLACE INTO boots (boot_us, settled, ring_end) VALUES (?1, 0, ?2)",
                rusqlite::params![at(BOOT).micros(), end],
            )
            .expect("a boot with an invalid recorder end");
        let result = store.classify_boots(&pass(None, "2026-12-01T12:01:00Z"));
        assert!(
            matches!(result, Err(StoreError::Unreadable { .. })),
            "invalid end {end} with no time: {result:?}"
        );
    }
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}

#[test]
fn a_restart_soon_after_a_crash_keeps_its_last_sign_of_life() {
    let dir = scratch("crash-loop");
    let mut store = open(&dir);
    let fields = restart_fields(0, "0x0", ZERO_RESTART, "false");
    let data = dirty_six_minutes();
    Timeline {
        before: &[],
        after: &[restart(&fields), dirty(&data)],
    }
    .store(&mut store);
    let first_end = at("2026-12-01T11:59:58Z");
    store
        .classify_boots(&BootPass {
            recording: Some(SessionEnd::Unclean {
                last_alive: Some(first_end),
            }),
            current_boot: Some(at(BOOT)),
            now: at("2026-12-01T12:01:00Z"),
        })
        .expect("the first boot classifies");
    let third = kernel_started("2026-12-01T12:10:00.0000000Z");
    store_events(
        &mut store,
        "System",
        &[
            Fixture {
                provider: "Microsoft-Windows-Kernel-General",
                id: 12,
                level: 4,
                time: "2026-12-01T12:10:01.0000000Z",
                record: 200,
                data: &third,
            },
            Fixture {
                time: "2026-12-01T12:10:05.0000000Z",
                record: 201,
                ..restart(&fields)
            },
        ],
    );
    store
        .classify_boots(&BootPass {
            recording: Some(SessionEnd::Unclean {
                last_alive: Some(at("2026-12-01T12:09:00Z")),
            }),
            current_boot: Some(at("2026-12-01T12:10:00Z")),
            now: at("2026-12-01T12:11:00Z"),
        })
        .expect("the second boot classifies");
    let incidents = store.incidents(None).expect("incidents list");
    let first = incidents.first().expect("the first crash's incident");
    assert_eq!(
        first.first, first_end,
        "still placed at the recorder's newest sample: {:?}",
        first.reasons
    );
    assert_eq!(
        first.class,
        IncidentClass::HardResetOrPowerLoss,
        "{:?}",
        first.reasons
    );
    assert_eq!(incidents.len(), 2, "one incident per crash");
    drop(store);
    fs::remove_dir_all(&dir).expect("the test directory should be removable");
}
