use std::error::Error;
use std::fs;
use std::io::{self, StdoutLock, Write};
use std::path::{Path, PathBuf};

use blackbox_core::doctor::{
    CrashKeyFix, DoctorInputs, DoctorReport, LastBugCheck, MachineFacts, RecorderState,
    RegistryChange, RegistryData, UndoRecord, Verdict,
};
use blackbox_core::incidents::{Store, StoreAccess};
use blackbox_core::{ByteSize, RingSnapshot, SystemClock};
use blackbox_win::{Debugger, Elevation, RingFile};

use crate::data_location::{DataLocation, DataUse};
use crate::invocation::{Confirm, DoctorAction};
use crate::terminal::{Terminal, Tone};

/// The file in the data directory that keeps the values `doctor --fix` replaced.
const UNDO_FILE: &str = "doctor-undo.txt";

/// `blackbox doctor`: prints each check, then applies the recommended changes for `--fix` or
/// puts back the replaced values for `--undo`.
pub(crate) fn doctor(
    data_dir: Option<PathBuf>,
    action: DoctorAction,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    match action {
        DoctorAction::Probe => probe(data_dir, terminal),
        DoctorAction::Check | DoctorAction::Explain => {
            let inputs = inputs(data_dir.clone())?;
            let report = DoctorReport::of(&inputs);
            let mut out = io::stdout().lock();
            if let Some(terminal) = terminal {
                return Ok(checks(
                    &mut out,
                    terminal,
                    report,
                    action,
                    data_dir.as_deref(),
                )?);
            }
            write!(out, "{report}")?;
            writeln!(
                out,
                "Nothing was changed. `blackbox doctor --fix` applies the dump settings marked \
                 with it, from an elevated prompt."
            )?;
            Ok(())
        }
        DoctorAction::Fix { crash_key, confirm } => fix(data_dir, crash_key, confirm),
        DoctorAction::Undo => undo(data_dir),
    }
}

fn probe(data_dir: Option<PathBuf>, terminal: Option<Terminal>) -> Result<(), Box<dyn Error>> {
    use blackbox_core::{SourceState, Unit};
    use blackbox_win::OpenedSources;

    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let opened = OpenedSources::board(location.settings()?);
    let mut out = io::stdout().lock();
    if let Some(view) = terminal {
        view.title(&mut out, "Motherboard sensors")?;
    }
    for report in opened.reports {
        let (tone, text) = match report.state {
            SourceState::Available { channels } => (
                Tone::Good,
                format!("{channels} channels  {}", report.detail),
            ),
            SourceState::Absent { reason } => (Tone::Muted, reason),
            SourceState::Failed { reason } => (Tone::Warning, reason),
        };
        if let Some(view) = terminal {
            writeln!(
                out,
                "  {}  {}",
                view.paint(tone, format_args!("{:<8}", report.name)),
                view.wrap(text.trim_end(), 12)
            )?;
        } else {
            writeln!(out, "{}: {}", report.name, text.trim_end())?;
        }
    }
    let mut measured = 0;
    for mut source in opened.sources {
        let mut values = vec![None; source.channels().len()];
        if let Err(error) = source.sample(&mut values) {
            writeln!(out, "{}: {error}", source.name())?;
            continue;
        }
        writeln!(out)?;
        for (channel, value) in source.channels().iter().zip(values) {
            let reading = if let Some(value) = value {
                measured += 1;
                let precision = match channel.unit {
                    Unit::Volts => 3,
                    Unit::Rpm => 0,
                    _ => 1,
                };
                format!("{value:.precision$} {}", channel.unit.symbol())
            } else {
                "no reading".to_owned()
            };
            if let Some(view) = terminal {
                writeln!(
                    out,
                    "  {}  {}",
                    view.paint(Tone::Accent, format_args!("{reading:>12}")),
                    view.wrap(&channel.key, 16)
                )?;
            } else {
                writeln!(out, "{}  {reading}", channel.key)?;
            }
        }
    }
    if measured == 0 {
        writeln!(
            out,
            "No live motherboard readings. Other sensors can still record."
        )?;
    } else {
        writeln!(out, "\n{measured} live readings. No data was recorded.")?;
    }
    Ok(())
}

fn checks(
    out: &mut impl Write,
    terminal: Terminal,
    mut report: DoctorReport,
    action: DoctorAction,
    data_dir: Option<&Path>,
) -> io::Result<()> {
    use std::cmp::Reverse;

    terminal.title(out, "Crash readiness")?;
    for verdict in [Verdict::Fail, Verdict::Warn, Verdict::Ok] {
        let total = report
            .checks
            .iter()
            .filter(|check| check.verdict == verdict)
            .count();
        write!(
            out,
            "  {}",
            terminal.paint(tone(verdict), format_args!("{total} {verdict}"))
        )?;
    }
    writeln!(out, "    Nothing was changed.")?;
    report.checks.sort_by_key(|check| Reverse(check.verdict));
    let mut previous = None;
    for check in report.checks {
        if previous != Some(check.verdict) {
            writeln!(out)?;
            previous = Some(check.verdict);
        }
        let state = terminal.paint(tone(check.verdict), format_args!("{:<4}", check.verdict));
        let finding = terminal.wrap(&format!("{}: {}", check.name, check.found), 8);
        writeln!(out, "  {state}  {finding}")?;
        if action == DoctorAction::Explain || check.verdict != Verdict::Ok {
            writeln!(out, "        {}", terminal.wrap(&check.meaning, 8))?;
        }
        if let Some(fix) = check.fix {
            let fix = if action == DoctorAction::Check && !check.changes.is_empty() {
                "blackbox doctor --fix (administrator)"
            } else {
                &fix
            };
            writeln!(
                out,
                "        {}  {}",
                terminal.paint(Tone::Accent, "›"),
                terminal.wrap(&fix.replace('`', ""), 11)
            )?;
        }
    }
    if action == DoctorAction::Check {
        writeln!(out)?;
        terminal.hint(
            out,
            "blackbox doctor --all",
            "Show explanations and manual fixes",
            data_dir,
        )?;
        terminal.hint(
            out,
            "blackbox doctor --probe",
            "Check motherboard sensors now",
            data_dir,
        )?;
    }
    writeln!(out)
}

fn tone(verdict: Verdict) -> Tone {
    match verdict {
        Verdict::Ok => Tone::Good,
        Verdict::Warn => Tone::Warning,
        Verdict::Fail => Tone::Error,
    }
}

/// Everything the checks decide from, read now.
pub(crate) fn inputs(data_dir: Option<PathBuf>) -> Result<DoctorInputs, Box<dyn Error>> {
    let dump = blackbox_win::dump_settings();
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let machine = MachineFacts {
        ram_bytes: blackbox_win::installed_memory(),
        kernel_bytes: blackbox_win::kernel_pool_bytes(),
        system_drive: blackbox_win::system_drive(),
        paging_files: blackbox_win::paging_files(),
        dedicated_dump_bytes: dump
            .dedicated_dump_file
            .as_deref()
            .and_then(|path| fs::metadata(path).ok())
            .map(|metadata| metadata.len()),
        dump_volume_free: blackbox_win::free_bytes(&dump.dump_file),
        service: blackbox_win::service_state(),
        recorder: recorder_state(&location.ring()),
        debugger: Debugger::find().map(|debugger| debugger.path().to_owned()),
        pawnio: blackbox_win::pawnio_doctor_state(location.settings().map(|s| s.pawnio)),
        last_bug_check: last_bug_check(&location.database()),
    };
    Ok(DoctorInputs {
        dump,
        keyboards: blackbox_win::keyboard_crash_settings(),
        machine,
    })
}

/// The newest bug check in the incident database at `database`, and whether its dump failed.
fn last_bug_check(database: &Path) -> LastBugCheck {
    if !database.exists() {
        return LastBugCheck::None;
    }
    let newest = Store::open(database, StoreAccess::Read).and_then(|store| {
        let newest = store
            .incidents(None)?
            .into_iter()
            .filter(|incident| incident.class.is_bug_check())
            .max_by_key(|incident| (incident.first, incident.id));
        match newest {
            Some(incident) => store.detail(incident.id),
            None => Ok(None),
        }
    });
    match newest {
        Ok(Some(detail)) => LastBugCheck::of(&detail),
        Ok(None) => LastBugCheck::None,
        Err(error) => LastBugCheck::Unreadable(error.to_string()),
    }
}

fn recorder_state(ring: &Path) -> RecorderState {
    use blackbox_core::Clock as _;

    if !ring.exists() {
        return RecorderState::NoRing(ring.to_owned());
    }
    let snapshot = RingFile::open_for_reading(ring)
        .map_err(|error| error.to_string())
        .and_then(|mut file| RingSnapshot::read(&mut file).map_err(|error| error.to_string()));
    let snapshot = match snapshot {
        Ok(snapshot) => snapshot,
        Err(error) => return RecorderState::Unreadable(error),
    };
    let Some(newest) = snapshot.newest_frame() else {
        return RecorderState::Empty;
    };
    match RingFile::writer_presence(ring) {
        Ok(writer) => RecorderState::Newest {
            age: SystemClock::start().utc().since(newest.sample.utc),
            writer,
        },
        Err(error) => RecorderState::Unreadable(error.to_string()),
    }
}

/// `doctor --fix`: shows each change, asks unless `--yes`, records the replaced values, then
/// applies the changes and reads each back.
fn fix(
    data_dir: Option<PathBuf>,
    crash_key: CrashKeyFix,
    confirm: Confirm,
) -> Result<(), Box<dyn Error>> {
    require_elevation("doctor --fix")?;
    let inputs = inputs(data_dir.clone())?;
    let changes = RegistryChange::plan(&inputs, crash_key);
    let mut out = io::stdout().lock();
    if changes.is_empty() {
        let crash_key = match crash_key {
            CrashKeyFix::Leave => String::new(),
            CrashKeyFix::EnableDefault => ", and a crash key is configured".to_owned(),
            CrashKeyFix::Set(combination) => format!(
                ", and the installed USB and PS/2 keyboard drivers already have {combination} \
                 as the crash key"
            ),
        };
        writeln!(
            out,
            "Nothing to change: the dump type, room for the dump, small dump count and \
             AlwaysKeepMemoryDump are as recommended{crash_key}."
        )?;
        return Ok(());
    }
    writeln!(out, "doctor --fix will set these registry values:")?;
    for change in &changes {
        writeln!(out, "  {change}")?;
    }
    if let CrashKeyFix::Set(combination) = crash_key {
        writeln!(
            out,
            "The crash key on the installed keyboard drivers becomes: {}.",
            combination.crash_key()
        )?;
    }
    if let Some(size) = changes.iter().find_map(|change| match change.new {
        RegistryData::Dword(mib) if change.value == "DumpFileSize" => Some(mib),
        _ => None,
    }) {
        writeln!(
            out,
            "Windows creates the dedicated dump file at the next restart, at its full size of {}, \
             and keeps it for the next crash's dump.",
            ByteSize(u64::from(size) << 20)
        )?;
    }
    writeln!(
        out,
        "Each takes effect after the next restart. Nothing is deleted, and `blackbox doctor \
         --undo` puts the previous values back."
    )?;
    if confirm == Confirm::Ask && !ask(&mut out, "Apply these changes? [y/N] ")? {
        writeln!(out, "Nothing was changed.")?;
        return Ok(());
    }
    let location = DataLocation::resolve(data_dir, DataUse::Record)?;
    let undo_path = location.dir().join(UNDO_FILE);
    let mut record = match fs::read_to_string(&undo_path) {
        Ok(text) => UndoRecord::parse(&text)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => UndoRecord::default(),
        Err(error) => return Err(format!("reading {} failed: {error}", undo_path.display()).into()),
    };
    record.add(&changes);
    fs::write(&undo_path, record.to_string())
        .map_err(|error| format!("writing {} failed: {error}", undo_path.display()))?;
    for change in &changes {
        blackbox_win::apply_registry_change(change).map_err(|error| {
            format!(
                "setting HKLM\\{}\\{} failed: {error}",
                change.key, change.value
            )
        })?;
        let now = blackbox_win::registry_data(&change.key, &change.value, &change.new);
        if now.as_ref() != Some(&change.new) {
            return Err(format!(
                "HKLM\\{}\\{} reads {now:?} after it was set to {}",
                change.key, change.value, change.new
            )
            .into());
        }
        writeln!(out, "Set {change}")?;
    }
    writeln!(
        out,
        "Done. Restart Windows for the changes to take effect. The previous values are in {}.",
        undo_path.display()
    )?;
    Ok(())
}

/// `doctor --undo`: puts back each value the record holds, then renames the record so a second
/// undo has nothing to do.
fn undo(data_dir: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    require_elevation("doctor --undo")?;
    let location = DataLocation::resolve(data_dir, DataUse::Record)?;
    let undo_path = location.dir().join(UNDO_FILE);
    let text = match fs::read_to_string(&undo_path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            writeln!(
                io::stdout().lock(),
                "Nothing to undo: there is no {}.",
                undo_path.display()
            )?;
            return Ok(());
        }
        Err(error) => return Err(format!("reading {} failed: {error}", undo_path.display()).into()),
    };
    let record = UndoRecord::parse(&text)?;
    let mut out = io::stdout().lock();
    for entry in &record.entries {
        let dedicated = (entry.value == "DedicatedDumpFile")
            .then(|| {
                blackbox_win::registry_data(
                    &entry.key,
                    &entry.value,
                    &RegistryData::String(String::new()),
                )
            })
            .flatten();
        blackbox_win::restore_registry_value(entry).map_err(|error| {
            format!(
                "restoring HKLM\\{}\\{} failed: {error}",
                entry.key, entry.value
            )
        })?;
        match entry.previous {
            Some(value) => writeln!(
                out,
                "Restored HKLM\\{}\\{} to {value}",
                entry.key, entry.value
            )?,
            None => writeln!(
                out,
                "Removed HKLM\\{}\\{}, which wasn't set before --fix",
                entry.key, entry.value
            )?,
        }
        if let Some(path) = dedicated {
            writeln!(
                out,
                "Windows doesn't delete the dedicated dump file {path}; if it is still there after \
                 the next restart, delete it to free its space."
            )?;
        }
    }
    let done = undo_path.with_extension("undone.txt");
    fs::rename(&undo_path, &done)
        .map_err(|error| format!("renaming {} failed: {error}", undo_path.display()))?;
    writeln!(
        out,
        "Done. Restart Windows for the restored values to take effect. The record is kept as {}.",
        done.display()
    )?;
    Ok(())
}

/// Asks `question` on the console and returns whether the answer is yes.
fn ask(out: &mut StdoutLock<'_>, question: &str) -> Result<bool, Box<dyn Error>> {
    use std::io::BufRead as _;

    write!(out, "{question}")?;
    out.flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn require_elevation(command: &str) -> Result<(), Box<dyn Error>> {
    if Elevation::current()? == Elevation::Limited {
        return Err(format!(
            "`blackbox {command}` changes HKEY_LOCAL_MACHINE, so it needs an elevated prompt; \
             nothing was changed"
        )
        .into());
    }
    Ok(())
}
