use std::fmt::{self, Display, Formatter};
use std::path::Path;

use crate::byte_size::ByteSize;
use crate::doctor::doctor_check::{DoctorCheck, Verdict};
use crate::doctor::doctor_report;
use crate::doctor::dump_settings::{CRASH_CONTROL_KEY, DumpSettings, DumpType};
use crate::doctor::machine_facts::{LastBugCheck, MachineFacts};
use crate::doctor::paging_file::{self, PagingFile, PagingFileSizing};
use crate::doctor::registry_change::{RegistryChange, RegistryData};

/// The name of the check of the room a dump has.
pub(super) const ROOM: &str = "Room for the dump";

/// The dedicated dump file `doctor --fix` sets, at the root of the drive of `DumpFile`.
pub const DEDICATED_DUMP_NAME: &str = "DedicatedDump.sys";

/// What a dump holds beyond memory at most: 1 MiB of header and up to 256 MiB of driver data,
/// as Microsoft's page file sizing guide says of a complete dump.
const DUMP_EXTRA: u64 = 257 << 20;

const MIB: u64 = 1 << 20;

/// The largest dump Windows can write with `ram` bytes of memory: all of it, plus the header
/// and driver data. A kernel dump holds less, but how much less no API says before the crash,
/// and on a busy machine it can hold most of memory.
pub(super) fn largest_dump(ram: Option<u64>) -> Option<u64> {
    ram.map(|ram| ram.saturating_add(DUMP_EXTRA))
}

/// What backs the dump while Windows writes it.
enum Storage<'facts> {
    /// `DedicatedDumpFile`, with `DumpFileSize` in MiB when it is set and not 0, and the
    /// file's size when Windows has created it.
    Dedicated {
        path: &'facts Path,
        size_mib: Option<u32>,
        on_disk: Option<u64>,
    },
    /// The page file on the boot volume.
    PageFile(&'facts PagingFile),
}

/// How much of a dump its storage holds.
enum Room {
    /// Windows sizes it for any dump of this type at boot.
    Enough,
    /// This many bytes.
    Bytes(u64),
    /// The page file's size couldn't be read.
    Unknown,
    /// `DumpFileSize` asks for `asked` bytes, room for any dump, but the dedicated dump file
    /// isn't that large yet, since Windows creates and resizes it only at boot.
    Pending { asked: u64, on_disk: Option<u64> },
    /// The dedicated dump file isn't created yet, and `DumpFileSize` asks for too little or
    /// leaves its size to Windows.
    NotCreated,
}

impl<'facts> Storage<'facts> {
    /// What backs the dump, or what was found instead when nothing does.
    fn of(dump: &'facts DumpSettings, machine: &'facts MachineFacts) -> Result<Self, String> {
        if let Some(path) = &dump.dedicated_dump_file {
            return Ok(Self::Dedicated {
                path,
                size_mib: dump.dump_file_size_mib.filter(|&mib| mib > 0),
                on_disk: machine.dedicated_dump_bytes,
            });
        }
        if let Some(file) = machine
            .paging_files
            .iter()
            .find(|file| file.drive() == machine.system_drive)
        {
            return Ok(Self::PageFile(file));
        }
        let others: Vec<&str> = machine
            .paging_files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        Err(if others.is_empty() {
            format!("no page file at all, none on {}", machine.system_drive)
        } else {
            format!(
                "none on the boot volume {}, only {}",
                machine.system_drive,
                others.join(", ")
            )
        })
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Dedicated { .. } => "dedicated dump file",
            Self::PageFile(_) => "page file",
        }
    }

    /// How much of a dump of `kind`, at most `need` bytes, this holds.
    fn room(&self, kind: DumpType, need: u64) -> Room {
        match *self {
            Self::Dedicated {
                size_mib, on_disk, ..
            } => match (size_mib.map(|mib| u64::from(mib) * MIB), on_disk) {
                (_, Some(bytes)) if bytes >= need => Room::Bytes(bytes),
                (Some(asked), on_disk) if asked >= need => Room::Pending { asked, on_disk },
                (_, Some(bytes)) => Room::Bytes(bytes),
                (_, None) => Room::NotCreated,
            },
            Self::PageFile(file)
                if matches!(kind, DumpType::Complete | DumpType::Active)
                    && file.sizing == PagingFileSizing::SystemManaged =>
            {
                Room::Enough
            }
            Self::PageFile(file) => file.size.map_or(Room::Unknown, Room::Bytes),
        }
    }
}

impl Display for Storage<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dedicated {
                path,
                size_mib,
                on_disk,
            } => {
                write!(f, "dedicated dump file {} (", path.display())?;
                match (on_disk, size_mib) {
                    (Some(bytes), _) => write!(f, "{})", ByteSize(*bytes)),
                    (None, Some(mib)) => write!(
                        f,
                        "DumpFileSize {}, not created yet)",
                        ByteSize(u64::from(*mib) * MIB)
                    ),
                    (None, None) => f.write_str("sized by Windows, not created yet)"),
                }
            }
            Self::PageFile(file) => {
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
                write!(f, "{} ({size}, {sizing})", file.path)
            }
        }
    }
}

/// The dedicated dump file `doctor --fix` sets so a dump of any size fits, or why it can't.
struct DedicatedFix {
    /// The values `--fix` sets, empty when the drive lacks the room.
    changes: Vec<RegistryChange>,
    /// What to run or do.
    fix: String,
}

impl DedicatedFix {
    /// A dedicated dump file of `need` bytes on the drive of `DumpFile`, when that drive has
    /// twice `need` free: Windows copies the dump out of the dedicated file into `DumpFile` at
    /// the next boot, and Microsoft's KB957517 says that copy fails on one volume with less.
    fn plan(dump: &DumpSettings, machine: &MachineFacts, need: u64) -> Option<Self> {
        let drive = paging_file::drive_of(&dump.dump_file.display().to_string());
        let mib = u32::try_from(need.div_ceil(MIB)).ok()?;
        if dump.dedicated_dump_file.is_some()
            && dump.dump_file_size_mib.is_some_and(|set| set >= mib)
        {
            return None;
        }
        let path = match &dump.dedicated_dump_file {
            Some(path) => path.display().to_string(),
            None if drive.is_empty() || drive == "?:" => return None,
            None => format!(r"{drive}\{DEDICATED_DUMP_NAME}"),
        };
        let size = ByteSize(u64::from(mib) * MIB);
        let commands = format!(
            r#"`reg add "HKLM\{CRASH_CONTROL_KEY}" /v DedicatedDumpFile /t REG_SZ /d "{path}" /f` and `{}`"#,
            doctor_report::reg_add("DumpFileSize", mib)
        );
        let dedicated_drive = paging_file::drive_of(&path);
        if dedicated_drive != drive {
            return Some(Self {
                changes: Vec::new(),
                fix: format!(
                    "run `{}` elevated, with {size} free on {dedicated_drive}; takes effect after \
                     a restart",
                    doctor_report::reg_add("DumpFileSize", mib)
                ),
            });
        }
        let free = machine.dump_volume_free.unwrap_or(0);
        if free < need.saturating_mul(2) {
            return Some(Self {
                changes: Vec::new(),
                fix: format!(
                    "make room for a dedicated dump file of {size}: free {} on {drive} and run \
                     `blackbox doctor --fix`, or run {commands} elevated with a path on a drive \
                     with that much free; takes effect after a restart",
                    ByteSize(need.saturating_mul(2)),
                ),
            });
        }
        let mut changes = Vec::new();
        if dump.dedicated_dump_file.is_none() {
            changes.push(RegistryChange {
                key: CRASH_CONTROL_KEY.to_owned(),
                value: "DedicatedDumpFile".to_owned(),
                previous: None,
                new: RegistryData::String(path.clone()),
            });
        }
        changes.push(RegistryChange::dword(
            CRASH_CONTROL_KEY,
            "DumpFileSize",
            dump.dump_file_size_mib,
            mib,
        ));
        Some(Self {
            changes,
            fix: format!(
                "`blackbox doctor --fix` sets a dedicated dump file of {size} at {path}, or run \
                 {commands} elevated; takes effect after a restart"
            ),
        })
    }
}

/// Whether the page file or dedicated dump file can hold the largest dump this machine can
/// write, and the dedicated dump file `--fix` sets when it can't.
pub(super) fn dump_room(dump: &DumpSettings, machine: &MachineFacts) -> DoctorCheck {
    let kind = dump.dump_type();
    let storage = Storage::of(dump, machine);
    let found = match &storage {
        Ok(storage) => storage.to_string(),
        Err(missing) => missing.clone(),
    };
    if kind == DumpType::None {
        return doctor_report::check(
            ROOM,
            Verdict::Ok,
            found,
            "No dump is written, so none needs room.",
            None,
        );
    }
    let need = largest_dump(machine.ram_bytes);
    let dedicated = need
        .filter(|_| kind.writes_memory_dump())
        .and_then(|need| DedicatedFix::plan(dump, machine, need));
    let with_fix = |report: DoctorCheck| match &dedicated {
        Some(dedicated) => DoctorCheck {
            fix: Some(dedicated.fix.clone()),
            changes: dedicated.changes.clone(),
            ..report
        },
        None => report,
    };
    let Ok(storage) = storage else {
        return with_fix(doctor_report::check(
            ROOM,
            Verdict::Fail,
            found,
            "Windows writes a bug check's dump through a page file on the boot volume, or a \
             dedicated dump file, and writes none without one.",
            Some(format!(
                "System Properties > Advanced > Performance Settings > Advanced > Virtual memory: \
                 give {} a system-managed page file, then restart",
                machine.system_drive
            )),
        ));
    };
    if !kind.writes_memory_dump() {
        return doctor_report::check(
            ROOM,
            Verdict::Ok,
            found,
            "A small dump needs a few MiB, which this has.",
            None,
        );
    }
    let Some(need) = need else {
        return doctor_report::check(
            ROOM,
            Verdict::Ok,
            found,
            "Installed memory couldn't be read, so the room a dump needs is unchecked.",
            None,
        );
    };
    let report = sized_room(&storage, kind, need, machine.kernel_bytes, found);
    if report.verdict == Verdict::Ok {
        report
    } else {
        with_fix(report)
    }
}

/// The room check for a dump that writes `MEMORY.DMP`, of at most `need` bytes, in `storage`.
fn sized_room(
    storage: &Storage<'_>,
    kind: DumpType,
    need: u64,
    kernel: Option<u64>,
    found: String,
) -> DoctorCheck {
    let name = storage.name();
    let need_text = ByteSize(need);
    let complete = matches!(kind, DumpType::Complete | DumpType::Active);
    match storage.room(kind, need) {
        Room::Enough => doctor_report::check(
            ROOM,
            Verdict::Ok,
            found,
            &format!(
                "A complete dump needs {need_text}, memory plus 257 MiB; Windows sizes a \
                     system-managed page file for it at boot when the disk has room."
            ),
            None,
        ),
        Room::Bytes(bytes) if bytes >= need => doctor_report::check(
            ROOM,
            Verdict::Ok,
            found,
            &format!(
                "A dump can grow to all of memory, {need_text} with its header, and the \
                     {name} has room for that."
            ),
            None,
        ),
        Room::Bytes(bytes) if complete => doctor_report::check(
            ROOM,
            Verdict::Fail,
            found,
            &format!(
                "A complete dump needs {need_text}, memory plus 257 MiB, and the {name} holds \
                 {}, so Windows writes none.",
                ByteSize(bytes)
            ),
            None,
        ),
        Room::Bytes(bytes) if kernel.is_some_and(|kernel| bytes < kernel) => doctor_report::check(
            ROOM,
            Verdict::Fail,
            found,
            &format!(
                "The kernel's pools alone hold {}, more than the {name}'s {}, so a kernel dump \
                 doesn't fit and Windows writes none.",
                ByteSize(kernel.unwrap_or(0)),
                ByteSize(bytes)
            ),
            None,
        ),
        Room::Bytes(bytes) => doctor_report::check(
            ROOM,
            Verdict::Warn,
            found,
            &format!(
                "A kernel dump holds the kernel's memory, which no API measures before a crash \
                 and which can grow to most of memory, {need_text} at most with its header. The \
                 {name} holds {}, so Windows may stop writing a dump partway, which volmgr 161 \
                 reports at the next boot.",
                ByteSize(bytes)
            ),
            None,
        ),
        Room::Pending { asked, on_disk } => pending(found, asked, on_disk),
        Room::NotCreated => doctor_report::check(
            ROOM,
            Verdict::Warn,
            found,
            &format!(
                "A dump can grow to {need_text}, and the dedicated dump file isn't created yet \
                 and asks for less than that, or leaves its size to Windows."
            ),
            None,
        ),
        Room::Unknown => doctor_report::check(
            ROOM,
            Verdict::Warn,
            found,
            &format!(
                "A dump can grow to {need_text}, and the {name}'s size couldn't be read, so \
                 whether a dump fits is unknown."
            ),
            None,
        ),
    }
}

/// Whether Windows finished the dump of the newest bug check, which shows whether the dump
/// settings work: the other checks can only predict that.
pub(super) fn last_dump(last: &LastBugCheck, room: &DoctorCheck) -> DoctorCheck {
    let name = "Last crash dump";
    match last {
        LastBugCheck::None => doctor_report::check(
            name,
            Verdict::Ok,
            "no bug check recorded yet".to_owned(),
            "The incident database holds no bug check, so no dump has been needed since \
             blackbox started recording.",
            None,
        ),
        LastBugCheck::Unreadable(error) => doctor_report::check(
            name,
            Verdict::Warn,
            format!("the incident database can't be read: {error}"),
            "Whether the last dump was written is unknown.",
            None,
        ),
        LastBugCheck::Seen {
            incident,
            dump_failed: None,
        } => doctor_report::check(
            name,
            Verdict::Ok,
            format!("incident #{incident} reported no error writing its dump"),
            "Windows reported no failure writing the dump of the newest bug check.",
            None,
        ),
        LastBugCheck::Seen {
            incident,
            dump_failed: Some(event),
        } => {
            let found = format!("incident #{incident}: {event}");
            if room.verdict == Verdict::Ok {
                doctor_report::check(
                    name,
                    Verdict::Warn,
                    found,
                    &format!(
                        "Windows couldn't finish the dump of the newest bug check. {ROOM} is fine \
                         now, but only the next crash shows whether its dump is written in full."
                    ),
                    Some(
                        "optional: save your work, press the crash key, and run `blackbox \
                         doctor` after the restart"
                            .to_owned(),
                    ),
                )
            } else {
                doctor_report::check(
                    name,
                    Verdict::Fail,
                    found,
                    &format!(
                        "Windows couldn't finish the dump of the newest bug check, most often \
                         because the page file or dedicated dump file is smaller than the dump. \
                         {ROOM} says what is short."
                    ),
                    room.fix.clone(),
                )
            }
        }
    }
}

/// The room check for a dedicated dump file whose `DumpFileSize` asks for `asked` bytes, room
/// for any dump, while the file on disk, if any, is smaller: Windows creates and resizes it only
/// at boot.
fn pending(found: String, asked: u64, on_disk: Option<u64>) -> DoctorCheck {
    let meaning = match on_disk {
        None => format!(
            "The dedicated dump file is set to {}, room for any dump, but Windows creates it only \
             at boot, so until the next restart a dump still goes through the page file.",
            ByteSize(asked)
        ),
        Some(bytes) => format!(
            "The dedicated dump file is {}, smaller than the {} DumpFileSize asks for. Windows \
             sizes it only at boot; if it stays this size after a restart, Windows didn't follow \
             DumpFileSize.",
            ByteSize(bytes),
            ByteSize(asked)
        ),
    };
    doctor_report::check(
        ROOM,
        Verdict::Warn,
        found,
        &meaning,
        Some("restart Windows".to_owned()),
    )
}
