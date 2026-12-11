use std::error::Error;
use std::fs;
use std::io::{self, StdoutLock, Write as _};
use std::path::{Path, PathBuf};

use blackbox_core::doctor::{
    CrashKeyFix, DoctorInputs, DoctorReport, MachineFacts, RecorderState, RegistryChange,
    UndoRecord,
};
use blackbox_core::{RingSnapshot, SystemClock};
use blackbox_win::{Debugger, Elevation, RingFile};

use crate::data_location::{DataLocation, DataUse};
use crate::invocation::{Confirm, DoctorAction};

/// The file in the data directory that keeps the values `doctor --fix` replaced.
const UNDO_FILE: &str = "doctor-undo.txt";

/// `blackbox doctor`: prints each check, then applies the recommended changes for `--fix` or
/// puts back the replaced values for `--undo`.
pub(crate) fn doctor(
    data_dir: Option<PathBuf>,
    action: DoctorAction,
) -> Result<(), Box<dyn Error>> {
    match action {
        DoctorAction::Check => {
            let inputs = inputs(data_dir)?;
            write!(io::stdout().lock(), "{}", DoctorReport::of(&inputs))?;
            writeln!(
                io::stdout().lock(),
                "Nothing was changed. `blackbox doctor --fix` applies the dump settings marked \
                 with it, from an elevated prompt."
            )?;
            Ok(())
        }
        DoctorAction::Fix { crash_key, confirm } => fix(data_dir, crash_key, confirm),
        DoctorAction::Undo => undo(data_dir),
    }
}

/// Everything the checks decide from, read now.
fn inputs(data_dir: Option<PathBuf>) -> Result<DoctorInputs, Box<dyn Error>> {
    let dump = blackbox_win::dump_settings();
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let dump_path = dump
        .dump_file
        .clone()
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\MEMORY.DMP"));
    let minidumps = dump
        .minidump_dir
        .as_deref()
        .map_or_else(|| Err("MinidumpDir isn't set".to_owned()), count_minidumps);
    let machine = MachineFacts {
        ram_bytes: blackbox_win::installed_memory(),
        kernel_bytes: blackbox_win::kernel_pool_bytes(),
        system_drive: blackbox_win::system_drive(),
        paging_files: blackbox_win::paging_files(),
        dump_volume_free: blackbox_win::free_bytes(&dump_path),
        memory_dump_size: fs::metadata(&dump_path).ok().map(|metadata| metadata.len()),
        minidumps,
        service: blackbox_win::service_state(),
        recorder: recorder_state(&location.ring()),
        debugger: Debugger::find().map(|debugger| debugger.path().to_owned()),
    };
    Ok(DoctorInputs {
        dump,
        keyboards: blackbox_win::keyboard_crash_settings(),
        machine,
    })
}

/// How many `.dmp` files `folder` holds; listing needs no elevation.
fn count_minidumps(folder: &Path) -> Result<usize, String> {
    match fs::read_dir(folder) {
        Ok(entries) => Ok(entries
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("dmp"))
            })
            .count()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.to_string()),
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
        writeln!(
            out,
            "Nothing to change: the dump type, small dump count and AlwaysKeepMemoryDump are \
             as recommended{}.",
            if crash_key == CrashKeyFix::EnableDefault {
                ", and a crash key is configured"
            } else {
                ""
            }
        )?;
        return Ok(());
    }
    writeln!(out, "doctor --fix will set these registry values:")?;
    for change in &changes {
        writeln!(out, "  {change}")?;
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
        let now = blackbox_win::registry_dword(&change.key, &change.value);
        if now != Some(change.new) {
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
