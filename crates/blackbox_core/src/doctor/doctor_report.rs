use std::fmt::{self, Display, Formatter};
use std::time::Duration;

use crate::byte_size::ByteSize;
use crate::doctor::crash_key::{CrashKeySetting, KeyboardCrashSettings};
use crate::doctor::doctor_check::{DoctorCheck, Verdict};
use crate::doctor::dump_settings::{CRASH_CONTROL_KEY, DEFAULT_MINIDUMPS, DumpSettings, DumpType};
use crate::doctor::machine_facts::{MachineFacts, PawnioState, RecorderState, ServiceState};
use crate::doctor::registry_change::RegistryChange;
use crate::doctor::{dump_room, paging_file};
use crate::incidents::Span;
use crate::settings::SETTINGS_FILE;
use crate::status_report::WriterPresence;

/// The `MinidumpsCount` `doctor --fix` sets: ten times Windows' default of 5, about 50 MB of
/// small dumps on a desktop.
pub const RECOMMENDED_MINIDUMPS: u32 = 50;

/// The value Windows uses for an automatic memory dump, which `--fix` sets.
const AUTOMATIC_DUMP: u32 = 7;

/// How old the recorder's newest sample may be while it records: it commits every 250 ms.
const FRESH_SAMPLE: Duration = Duration::from_secs(5);

/// Everything `doctor` decides from: the dump settings, each keyboard driver's crash key values
/// and what it read about the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorInputs {
    /// The crash dump settings.
    pub dump: DumpSettings,
    /// Each keyboard driver's crash key values.
    pub keyboards: Vec<KeyboardCrashSettings>,
    /// The page files, memory, disk space, service, recorder, debugger and last bug check.
    pub machine: MachineFacts,
}

/// The checks `doctor` prints, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    /// Each check and what it found.
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    /// Every check, decided from `inputs`.
    #[must_use]
    pub fn of(inputs: &DoctorInputs) -> Self {
        let dump = &inputs.dump;
        let machine = &inputs.machine;
        let room = dump_room::dump_room(dump, machine);
        let last = dump_room::last_dump(&machine.last_bug_check, &room);
        Self {
            checks: vec![
                dump_type(dump),
                always_keep(dump),
                minidumps_count(dump),
                room,
                last,
                crash_key(&inputs.keyboards),
                service(&machine.service),
                recorder(&machine.recorder),
                debugger(machine),
                pawnio(&machine.pawnio),
                free_space(dump, machine),
            ],
        }
    }
}

impl Display for DoctorReport {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for check in &self.checks {
            write!(f, "{check}")?;
        }
        let count = |verdict: Verdict| {
            self.checks
                .iter()
                .filter(|check| check.verdict == verdict)
                .count()
        };
        writeln!(
            f,
            "\n{} OK, {} WARN, {} FAIL",
            count(Verdict::Ok),
            count(Verdict::Warn),
            count(Verdict::Fail)
        )
    }
}

/// The `reg add` command that sets the `CrashControl` value `name` to `data`.
pub(super) fn reg_add(name: &str, data: u32) -> String {
    format!(r#"reg add "HKLM\{CRASH_CONTROL_KEY}" /v {name} /t REG_DWORD /d {data} /f"#)
}

/// The change that sets the `CrashControl` value `name` from `previous` to `new`.
fn crash_control(name: &str, previous: Option<u32>, new: u32) -> RegistryChange {
    RegistryChange::dword(CRASH_CONTROL_KEY, name, previous, new)
}

pub(super) fn check(
    name: &'static str,
    verdict: Verdict,
    found: String,
    meaning: &str,
    fix: Option<String>,
) -> DoctorCheck {
    DoctorCheck {
        name,
        verdict,
        found,
        meaning: meaning.to_owned(),
        fix,
        changes: Vec::new(),
    }
}

fn dump_type(dump: &DumpSettings) -> DoctorCheck {
    let kind = dump.dump_type();
    let found = match dump.crash_dump_enabled {
        Some(_) => format!("{kind} (CrashDumpEnabled)"),
        None => format!("{kind}, Windows' default, since CrashDumpEnabled isn't set"),
    };
    let fix = Some(format!(
        "`blackbox doctor --fix` sets automatic, or run `{}` elevated; takes effect after a restart",
        reg_add("CrashDumpEnabled", AUTOMATIC_DUMP)
    ));
    let name = "Crash dump type";
    let report = match kind {
        DumpType::Automatic | DumpType::Kernel => check(
            name,
            Verdict::Ok,
            found,
            "A bug check writes MEMORY.DMP with the kernel's memory, which holds the drivers' \
             state, and a small dump beside it.",
            None,
        ),
        DumpType::Complete | DumpType::Active => check(
            name,
            Verdict::Ok,
            found,
            "A bug check writes MEMORY.DMP with more than the kernel's memory, which needs a page \
             file as large as memory.",
            None,
        ),
        DumpType::Small => check(
            name,
            Verdict::Warn,
            found,
            "A bug check writes only a small dump: the code, one stack and the driver list, \
             without the kernel memory that shows what the other processors and drivers were \
             doing. Automatic or kernel is recommended.",
            fix,
        ),
        DumpType::None => check(
            name,
            Verdict::Fail,
            found,
            "A bug check writes no dump at all, so it leaves only its code in the event log.",
            fix,
        ),
        DumpType::Unknown(_) => check(
            name,
            Verdict::Warn,
            found,
            "Microsoft documents 0, 1, 2, 3 and 7; what Windows does with this value is unknown.",
            fix,
        ),
    };
    let changes: Vec<RegistryChange> = (report.verdict != Verdict::Ok)
        .then(|| crash_control("CrashDumpEnabled", dump.crash_dump_enabled, AUTOMATIC_DUMP))
        .into_iter()
        .collect();
    DoctorCheck { changes, ..report }
}

fn always_keep(dump: &DumpSettings) -> DoctorCheck {
    let name = "Keep MEMORY.DMP when space is low";
    if dump.always_keep_memory_dump == Some(1) {
        return check(
            name,
            Verdict::Ok,
            "yes (AlwaysKeepMemoryDump 1)".to_owned(),
            "Windows keeps MEMORY.DMP at the next boot even when the disk is low on free space.",
            None,
        );
    }
    let found = match dump.always_keep_memory_dump {
        Some(value) => format!("no (AlwaysKeepMemoryDump {value})"),
        None => "no, since AlwaysKeepMemoryDump isn't set".to_owned(),
    };
    let writes = dump.dump_type().writes_memory_dump();
    DoctorCheck {
        changes: vec![crash_control(
            "AlwaysKeepMemoryDump",
            dump.always_keep_memory_dump,
            1,
        )],
        ..check(
            name,
            if writes { Verdict::Warn } else { Verdict::Ok },
            found,
            "Windows may delete MEMORY.DMP at the next boot when the disk is low on free space, \
             before anything copies it.",
            writes.then(|| {
                format!(
                    "`blackbox doctor --fix`, or run `{}` elevated",
                    reg_add("AlwaysKeepMemoryDump", 1)
                )
            }),
        )
    }
}

fn minidumps_count(dump: &DumpSettings) -> DoctorCheck {
    let kept = dump.minidumps_kept();
    let found = match dump.minidumps_count {
        Some(value) => format!("{value} (MinidumpsCount)"),
        None => format!("{kept}, Windows' default, since MinidumpsCount isn't set"),
    };
    let name = "Small dumps kept";
    if kept > DEFAULT_MINIDUMPS {
        return check(
            name,
            Verdict::Ok,
            found,
            "Windows deletes the oldest small dump past this many, so this many crashes keep \
             their dumps.",
            None,
        );
    }
    DoctorCheck {
        changes: vec![crash_control(
            "MinidumpsCount",
            dump.minidumps_count,
            RECOMMENDED_MINIDUMPS,
        )],
        ..check(
            name,
            Verdict::Warn,
            found,
            &format!(
                "Windows deletes the oldest small dump past {kept}, so a run of crashes erases \
                 the dumps of the first ones. {RECOMMENDED_MINIDUMPS} is recommended."
            ),
            Some(format!(
                "`blackbox doctor --fix`, or run `{}` elevated",
                reg_add("MinidumpsCount", RECOMMENDED_MINIDUMPS)
            )),
        )
    }
}

fn crash_key(keyboards: &[KeyboardCrashSettings]) -> DoctorCheck {
    let name = "Crash key";
    let mut working = Vec::new();
    let mut problems = Vec::new();
    for keyboard in keyboards {
        match keyboard.setting() {
            CrashKeySetting::Off => {}
            CrashKeySetting::On { key, from, caveat } => {
                working.push(format!(
                    "{key} on {} ({}, from {from})",
                    keyboard.driver.keyboards(),
                    keyboard.driver
                ));
                if let Some(caveat) = caveat {
                    problems.push(format!("{}: {caveat}", keyboard.driver));
                }
            }
            CrashKeySetting::Broken(reason) => {
                problems.push(format!("{}: {reason}", keyboard.driver));
            }
        }
    }
    let fix = Some(
        "`blackbox doctor --fix --crash-key` turns on the default, right Ctrl + Scroll Lock twice, \
         for USB and PS/2 keyboards; or run `reg add \
         \"HKLM\\SYSTEM\\CurrentControlSet\\Services\\kbdhid\\Parameters\" /v CrashOnCtrlScroll /t \
         REG_DWORD /d 1 /f` elevated; takes effect after a restart"
            .to_owned(),
    );
    if working.is_empty() {
        let mut found = "none configured".to_owned();
        if !problems.is_empty() {
            found = format!("none that works: {}", problems.join("; "));
        }
        return check(
            name,
            Verdict::Warn,
            found,
            "Without a crash key a freeze leaves no dump: you can only hold the power button, and \
             Windows then records nothing about why it hung.",
            if problems.is_empty() { fix } else { None },
        );
    }
    let mut found = working.join("; ");
    let verdict = if problems.is_empty() {
        Verdict::Ok
    } else {
        found = format!("{found}; but {}", problems.join("; "));
        Verdict::Warn
    };
    check(
        name,
        verdict,
        found,
        "During a freeze this bug checks with 0xE2 and writes a dump of the hang. It works from a \
         restart after it was set, and fails in a freeze at high interrupt level; a PS/2 keyboard \
         works in more of those than a USB one.",
        None,
    )
}

fn service(state: &ServiceState) -> DoctorCheck {
    let name = "blackbox service";
    match state {
        ServiceState::Running => check(
            name,
            Verdict::Ok,
            "installed and running".to_owned(),
            "It records in the background, archives new dumps and analyzes them.",
            None,
        ),
        ServiceState::NotInstalled => check(
            name,
            Verdict::Warn,
            "not installed".to_owned(),
            "Nothing records the seconds before a crash or copies dumps before Windows \
             overwrites them.",
            Some("run `blackbox install` elevated".to_owned()),
        ),
        ServiceState::Other(state) => check(
            name,
            Verdict::Fail,
            format!("installed but {state}"),
            "Nothing records while it isn't running.",
            Some(
                "run `sc.exe start blackbox` elevated, and read blackbox.log if it stops again"
                    .to_owned(),
            ),
        ),
        ServiceState::Unknown(error) => check(
            name,
            Verdict::Warn,
            format!("unknown: {error}"),
            "The service control manager couldn't be asked.",
            None,
        ),
    }
}

fn recorder(state: &RecorderState) -> DoctorCheck {
    let name = "Recorder";
    match state {
        RecorderState::NoRing(path) => check(
            name,
            Verdict::Warn,
            format!("no ring at {}", path.display()),
            "Nothing has recorded into this data directory.",
            Some("run `blackbox install` elevated, or pass the directory you record into with --data-dir".to_owned()),
        ),
        RecorderState::Unreadable(error) => check(
            name,
            Verdict::Warn,
            format!("the ring can't be read: {error}"),
            "Its samples can't be checked.",
            None,
        ),
        RecorderState::Empty => check(
            name,
            Verdict::Warn,
            "the ring holds no sample".to_owned(),
            "The recorder hasn't committed a sample yet.",
            None,
        ),
        RecorderState::Newest { age, writer } => match writer {
            WriterPresence::Writing if *age <= FRESH_SAMPLE => check(
                name,
                Verdict::Ok,
                format!("recording, newest sample {} old", Span(*age)),
                "The seconds before a crash will be in the ring.",
                None,
            ),
            WriterPresence::Writing => check(
                name,
                Verdict::Fail,
                format!("a recorder has the ring open, but its newest sample is {} old", Span(*age)),
                "The recorder is stuck: it commits every 250 ms when it works.",
                Some("restart the service with `sc.exe stop blackbox` and `sc.exe start blackbox`, elevated, and read blackbox.log".to_owned()),
            ),
            WriterPresence::Idle => check(
                name,
                Verdict::Warn,
                format!("not recording; newest sample {} old", Span(*age)),
                "Nothing records the seconds before the next crash.",
                Some("start the service, or `blackbox run`".to_owned()),
            ),
        },
    }
}

fn debugger(machine: &MachineFacts) -> DoctorCheck {
    let name = "Debugger for dump analysis";
    match &machine.debugger {
        Some(path) => check(
            name,
            Verdict::Ok,
            path.display().to_string(),
            "blackbox runs its `!analyze -v` on each new dump, for the failure bucket, faulting \
             module and stack.",
            None,
        ),
        None => check(
            name,
            Verdict::Warn,
            "the WinDbg app, which provides cdb.exe, isn't installed".to_owned(),
            "Dumps are archived but not analyzed, so incidents get no failure bucket or faulting \
             module.",
            Some("install WinDbg, such as with `winget install Microsoft.WinDbg`".to_owned()),
        ),
    }
}

fn pawnio(state: &PawnioState) -> DoctorCheck {
    let name = "PawnIO CPU sensors";
    let adds = "CPU temperatures, Intel limit reasons and core voltages, or AMD Tctl and CCD \
                temperatures";
    match state {
        PawnioState::Ready { channels, detail } => check(
            name,
            Verdict::Ok,
            format!("installed; the worker reads {channels} channels ({detail})"),
            &format!("The recorder records {adds}."),
            None,
        ),
        PawnioState::TurnedOff => check(
            name,
            Verdict::Ok,
            format!("turned off by `pawnio = off` in {SETTINGS_FILE}"),
            "The recorder never opens the driver, as you asked.",
            None,
        ),
        PawnioState::NeedsElevation => check(
            name,
            Verdict::Ok,
            "installed; this prompt isn't elevated, so it couldn't open the driver".to_owned(),
            "Only an elevated recorder can use it, such as the blackbox service, which runs as \
             SYSTEM. Run `blackbox doctor` from an elevated prompt to check that its module \
             loads.",
            None,
        ),
        PawnioState::NotInstalled => check(
            name,
            Verdict::Warn,
            "the PawnIO driver isn't installed".to_owned(),
            &format!(
                "Optional. With it the recorder also records {adds}, which show whether the \
                 processor overheated or throttled before a crash."
            ),
            Some(
                "optional: run `winget install namazso.PawnIO` elevated, then restart the \
                 recorder"
                    .to_owned(),
            ),
        ),
        PawnioState::BadSettings { reason } => check(
            name,
            Verdict::Warn,
            format!("left off: {reason}"),
            "The recorder doesn't use the driver while the settings file is invalid.",
            Some(format!(
                "write `pawnio = on` or `pawnio = off` in {SETTINGS_FILE}, or delete it"
            )),
        ),
        PawnioState::NothingToRead { reason } => check(
            name,
            Verdict::Warn,
            format!("installed, but nothing to read here: {reason}"),
            "The recorder records no CPU registers on this processor.",
            None,
        ),
        PawnioState::Failed { reason } => check(
            name,
            Verdict::Fail,
            format!("installed, but it failed: {reason}"),
            &format!("The recorder records none of the {adds} the driver should give."),
            Some(format!(
                "reinstall PawnIO with `winget install namazso.PawnIO`, or turn it off with \
                 `pawnio = off` in {SETTINGS_FILE}"
            )),
        ),
    }
}

fn free_space(dump: &DumpSettings, machine: &MachineFacts) -> DoctorCheck {
    let name = "Free space for MEMORY.DMP";
    let drive = paging_file::drive_of(&dump.dump_file.display().to_string());
    let Some(free) = machine.dump_volume_free else {
        return check(
            name,
            Verdict::Warn,
            format!("unknown on {drive}"),
            "The free space of the dump's volume couldn't be read.",
            None,
        );
    };
    let kind = dump.dump_type();
    let need = if kind.writes_memory_dump() {
        dump_room::largest_dump(machine.ram_bytes)
    } else {
        Some(1 << 20)
    };
    let found = format!("{} free on {drive}", ByteSize(free));
    match need {
        Some(need) if free < need => check(
            name,
            Verdict::Warn,
            found,
            &format!(
                "The dump may need {} there; Windows writes it from the page file or dedicated \
                 dump file at the next boot and needs room for it.",
                ByteSize(need)
            ),
            Some(format!("free space on {drive}")),
        ),
        _ => check(
            name,
            Verdict::Ok,
            found,
            "Enough room for the dump at the next boot.",
            None,
        ),
    }
}
