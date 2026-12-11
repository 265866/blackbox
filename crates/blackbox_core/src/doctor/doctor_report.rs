use std::fmt::{self, Display, Formatter};
use std::path::Path;
use std::time::Duration;

use crate::byte_size::ByteSize;
use crate::doctor::crash_key::{CrashKeySetting, KeyboardCrashSettings};
use crate::doctor::doctor_check::{DoctorCheck, Verdict};
use crate::doctor::dump_settings::{CRASH_CONTROL_KEY, DEFAULT_MINIDUMPS, DumpSettings, DumpType};
use crate::doctor::machine_facts::{MachineFacts, RecorderState, ServiceState};
use crate::doctor::paging_file::{self, PagingFile, PagingFileSizing};
use crate::incidents::Span;
use crate::status_report::WriterPresence;

/// The `MinidumpsCount` `doctor --fix` sets: ten times Windows' default of 5, about 50 MB of
/// small dumps on a desktop.
pub const RECOMMENDED_MINIDUMPS: u32 = 50;

/// How old the recorder's newest sample may be while it records: it commits every 250 ms.
const FRESH_SAMPLE: Duration = Duration::from_secs(5);

/// What a complete memory dump needs beyond the size of memory: 1 MiB of header and up to
/// 256 MiB of driver data, as Microsoft's page file sizing guide says.
const COMPLETE_DUMP_EXTRA: u64 = 257 << 20;

/// Everything `doctor` decides from: the dump settings, each keyboard driver's crash key values
/// and what it read about the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorInputs {
    /// The crash dump settings.
    pub dump: DumpSettings,
    /// Each keyboard driver's crash key values.
    pub keyboards: Vec<KeyboardCrashSettings>,
    /// The page files, memory, disk space, service, recorder and debugger.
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
        Self {
            checks: vec![
                dump_type(dump),
                auto_reboot(dump),
                always_keep(dump),
                minidumps_count(dump),
                dump_paths(dump, machine),
                page_file(dump, machine),
                crash_key(&inputs.keyboards),
                service(&machine.service),
                recorder(&machine.recorder),
                debugger(machine),
                free_space(dump, machine),
            ],
        }
    }

    /// The worst verdict, which sets the exit status.
    #[must_use]
    pub fn worst(&self) -> Verdict {
        self.checks
            .iter()
            .map(|check| check.verdict)
            .max()
            .unwrap_or(Verdict::Ok)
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
fn reg_add(name: &str, data: u32) -> String {
    format!(r#"reg add "HKLM\{CRASH_CONTROL_KEY}" /v {name} /t REG_DWORD /d {data} /f"#)
}

fn check(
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
        reg_add("CrashDumpEnabled", 7)
    ));
    let name = "Crash dump type";
    match kind {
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
    }
}

fn auto_reboot(dump: &DumpSettings) -> DoctorCheck {
    let name = "Restart after a bug check";
    match dump.auto_reboot {
        Some(0) => check(
            name,
            Verdict::Warn,
            "no (AutoReboot 0)".to_owned(),
            "After writing the dump the machine stays on the blue screen until you restart it, \
             so an unattended crash keeps it down. The dump is written either way.",
            Some(format!("run `{}` elevated", reg_add("AutoReboot", 1))),
        ),
        Some(value) => check(
            name,
            Verdict::Ok,
            format!("yes (AutoReboot {value})"),
            "Windows restarts once the dump is written, so an unattended crash comes back up.",
            None,
        ),
        None => check(
            name,
            Verdict::Ok,
            "yes, Windows' default, since AutoReboot isn't set".to_owned(),
            "Windows restarts once the dump is written, so an unattended crash comes back up.",
            None,
        ),
    }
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
    check(
        name,
        if dump.dump_type().writes_memory_dump() {
            Verdict::Warn
        } else {
            Verdict::Ok
        },
        found,
        "Windows may delete MEMORY.DMP at the next boot when the disk is low on free space, \
         before anything copies it.",
        Some(format!(
            "`blackbox doctor --fix`, or run `{}` elevated",
            reg_add("AlwaysKeepMemoryDump", 1)
        )),
    )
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
    check(
        name,
        Verdict::Warn,
        found,
        &format!(
            "Windows deletes the oldest small dump past {kept}, so a run of crashes erases the \
             dumps of the first ones. {RECOMMENDED_MINIDUMPS} is recommended."
        ),
        Some(format!(
            "`blackbox doctor --fix`, or run `{}` elevated",
            reg_add("MinidumpsCount", RECOMMENDED_MINIDUMPS)
        )),
    )
}

fn dump_paths(dump: &DumpSettings, machine: &MachineFacts) -> DoctorCheck {
    let memory = dump
        .dump_file
        .as_deref()
        .map_or_else(|| "not set".to_owned(), |path| path.display().to_string());
    let memory_state = match machine.memory_dump_size {
        Some(size) => format!("present, {}", ByteSize(size)),
        None => "absent".to_owned(),
    };
    let minidump = dump
        .minidump_dir
        .as_deref()
        .map_or_else(|| "not set".to_owned(), |path| path.display().to_string());
    let minidumps = match &machine.minidumps {
        Ok(count) => format!("{count} small dumps"),
        Err(error) => format!("not listed: {error}"),
    };
    let found =
        format!("MEMORY.DMP at {memory} ({memory_state}); small dumps in {minidump} ({minidumps})");
    if dump.dump_file.is_none() || dump.minidump_dir.is_none() {
        return check(
            "Dump files",
            Verdict::Warn,
            found,
            "Windows uses %SystemRoot%\\MEMORY.DMP and %SystemRoot%\\Minidump when these aren't \
             set, but blackbox can't tell where a changed setting would put them.",
            Some(format!(
                r#"run `reg add "HKLM\{CRASH_CONTROL_KEY}" /v DumpFile /t REG_EXPAND_SZ /d %SystemRoot%\MEMORY.DMP /f` and the same for MinidumpDir with %SystemRoot%\Minidump, elevated"#
            )),
        );
    }
    check(
        "Dump files",
        Verdict::Ok,
        found,
        "Windows overwrites MEMORY.DMP at the next crash; the blackbox service records its \
         size and hash and copies the small dumps into its archive.",
        None,
    )
}

fn page_file(dump: &DumpSettings, machine: &MachineFacts) -> DoctorCheck {
    let name = "Page file for the dump";
    let kind = dump.dump_type();
    if let Some(dedicated) = &dump.dedicated_dump_file {
        let size = match dump.dump_file_size_mib {
            Some(0) | None => "sized by Windows".to_owned(),
            Some(mib) => format!("{mib} MiB"),
        };
        return check(
            name,
            Verdict::Ok,
            format!("dedicated dump file {} ({size})", dedicated.display()),
            "The dump is written to the dedicated dump file, so it needs no page file.",
            None,
        );
    }
    let boot: Vec<&PagingFile> = machine
        .paging_files
        .iter()
        .filter(|file| file.drive() == machine.system_drive)
        .collect();
    let Some(file) = boot.first() else {
        let others: Vec<&str> = machine
            .paging_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        let found = if others.is_empty() {
            format!("no page file at all, none on {}", machine.system_drive)
        } else {
            format!(
                "none on the boot volume {}, only {}",
                machine.system_drive,
                others.join(", ")
            )
        };
        return check(
            name,
            if kind == DumpType::None {
                Verdict::Ok
            } else {
                Verdict::Fail
            },
            found,
            "Windows writes a bug check's dump through a page file on the boot volume, or a \
             dedicated dump file, and writes none without one.",
            Some(format!(
                "System Properties > Advanced > Performance Settings > Advanced > Virtual memory: \
                 give {} a system-managed page file, then restart",
                machine.system_drive
            )),
        );
    };
    let size = file.size.map_or_else(
        || "size unknown".to_owned(),
        |size| ByteSize(size).to_string(),
    );
    let sizing = match file.sizing {
        PagingFileSizing::SystemManaged => "system-managed".to_owned(),
        PagingFileSizing::Custom {
            initial_mib,
            max_mib,
        } => format!("custom, {initial_mib} to {max_mib} MiB"),
        PagingFileSizing::Unknown => "sizing not found in PagingFiles".to_owned(),
    };
    let found = format!("{} ({size}, {sizing})", file.path);
    let grow_fix = Some(format!(
        "System Properties > Advanced > Performance Settings > Advanced > Virtual memory: set {} \
         to system-managed, or to a custom size at least as large as the need above, then restart",
        machine.system_drive
    ));
    match kind {
        DumpType::None | DumpType::Small | DumpType::Unknown(_) => check(
            name,
            Verdict::Ok,
            found,
            "A small dump needs a page file of a few MiB on the boot volume, which this is.",
            None,
        ),
        DumpType::Complete | DumpType::Active => {
            complete_page_file(name, file, found, machine.ram_bytes, grow_fix)
        }
        DumpType::Kernel | DumpType::Automatic => {
            kernel_page_file(name, kind, file, found, machine.kernel_bytes, grow_fix)
        }
    }
}

/// The page file check for a complete or active dump, which needs memory plus 257 MiB.
fn complete_page_file(
    name: &'static str,
    file: &PagingFile,
    found: String,
    ram: Option<u64>,
    fix: Option<String>,
) -> DoctorCheck {
    let need = ram.map(|ram| ram + COMPLETE_DUMP_EXTRA);
    let enough = match (file.sizing, file.size, need) {
        (PagingFileSizing::SystemManaged, _, _) => true,
        (_, Some(size), Some(need)) => size >= need,
        _ => false,
    };
    let need_text = need.map_or_else(
        || "memory plus 257 MiB".to_owned(),
        |need| ByteSize(need).to_string(),
    );
    if enough {
        check(
            name,
            Verdict::Ok,
            found,
            &format!(
                "A complete dump needs {need_text}; Windows sizes a system-managed page \
                     file for it at boot when the disk has room."
            ),
            None,
        )
    } else {
        check(
            name,
            Verdict::Fail,
            found,
            &format!(
                "A complete dump needs a page file of {need_text}, memory plus 257 MiB, \
                     and Windows writes none into a smaller one."
            ),
            fix,
        )
    }
}

/// The page file check for a kernel or automatic dump, whose size depends on the kernel's
/// memory: at least its pools, which the dump holds with the rest of kernel memory.
fn kernel_page_file(
    name: &'static str,
    kind: DumpType,
    file: &PagingFile,
    found: String,
    kernel: Option<u64>,
    fix: Option<String>,
) -> DoctorCheck {
    let (Some(size), Some(kernel)) = (file.size, kernel) else {
        return check(
            name,
            Verdict::Ok,
            found,
            "A kernel dump needs a page file as large as the kernel's memory; its size or the \
             kernel's couldn't be read, so this is unchecked.",
            None,
        );
    };
    let pools = ByteSize(kernel);
    if size >= kernel.saturating_mul(2) {
        return check(
            name,
            Verdict::Ok,
            found,
            &format!(
                "A kernel dump needs room for the kernel's memory, whose pools hold {pools} now; \
                 the page file has twice that or more."
            ),
            None,
        );
    }
    let automatic = kind == DumpType::Automatic && file.sizing == PagingFileSizing::SystemManaged;
    if size >= kernel || automatic {
        return check(
            name,
            Verdict::Warn,
            found,
            &format!(
                "The kernel's pools hold {pools} now and the dump holds more than the pools, so a \
                 crash under load may not fit. An automatic dump grows a system-managed page file \
                 only after a crash whose dump didn't fit."
            ),
            fix,
        );
    }
    check(
        name,
        Verdict::Fail,
        found,
        &format!(
            "The kernel's pools alone hold {pools}, more than the page file, so a kernel dump \
             doesn't fit and Windows writes none."
        ),
        fix,
    )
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
            "cdb.exe not found in WinDbg or the Windows SDK's Debugging Tools".to_owned(),
            "Dumps are archived but not analyzed, so incidents get no failure bucket or faulting \
             module.",
            Some("install WinDbg, such as with `winget install Microsoft.WinDbg`".to_owned()),
        ),
    }
}

fn free_space(dump: &DumpSettings, machine: &MachineFacts) -> DoctorCheck {
    let name = "Free space for MEMORY.DMP";
    let path = dump
        .dump_file
        .as_deref()
        .unwrap_or(Path::new(r"C:\Windows\MEMORY.DMP"));
    let drive = paging_file::drive_of(&path.display().to_string());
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
    let need = match kind {
        DumpType::Complete | DumpType::Active => {
            machine.ram_bytes.map(|ram| ram + COMPLETE_DUMP_EXTRA)
        }
        DumpType::Kernel | DumpType::Automatic => {
            machine.kernel_bytes.map(|kernel| kernel.saturating_mul(2))
        }
        DumpType::None | DumpType::Small | DumpType::Unknown(_) => Some(1 << 20),
    };
    let found = format!("{} free on {drive}", ByteSize(free));
    match need {
        Some(need) if free < need => check(
            name,
            Verdict::Warn,
            found,
            &format!(
                "The dump may need {} there; Windows writes it from the page file at the next \
                 boot and needs room for it.",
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
