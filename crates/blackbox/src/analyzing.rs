use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, io};

use blackbox_core::dumps::{AnalysisResult, DumpAnalysis};
use blackbox_win::{Debugger, Elevation};

use crate::data_location::{DataLocation, DataUse};

/// The symbol cache's folder name in the data directory.
pub(crate) const SYMBOLS_DIR: &str = "symbols";

/// `blackbox analyze`: runs the debugger's analysis on `dump` and prints the fields that name
/// the failure.
pub(crate) fn analyze(
    data_dir: Option<PathBuf>,
    dump: &Path,
    timeout: Duration,
) -> Result<(), Box<dyn Error>> {
    use std::io::Write as _;

    if !dump.is_file() {
        return Err(format!("there is no dump file at {}", dump.display()).into());
    }
    let debugger = Debugger::find().ok_or(
        "no debugger found: dump analysis runs cdb.exe from WinDbg or the Windows SDK's \
         Debugging Tools; install WinDbg, such as with `winget install Microsoft.WinDbg`",
    )?;
    let symbols = symbol_cache(data_dir)?;
    let mut out = io::stdout().lock();
    writeln!(out, "Dump:       {}", dump.display())?;
    writeln!(out, "Debugger:   {}", debugger.path().display())?;
    writeln!(out, "Symbols:    {}", symbols.display())?;
    writeln!(
        out,
        "Analyzing; the first run downloads the symbols it needs, which can take minutes..."
    )?;
    out.flush()?;
    let started = Instant::now();
    let result = run(&debugger, dump, &symbols, timeout, &|| false);
    writeln!(out, "Took {:.1} s.\n", started.elapsed().as_secs_f64())?;
    match result {
        AnalysisResult::Analyzed(analysis) => {
            write!(out, "{analysis}")?;
            let terms = analysis.search_terms();
            if !terms.is_empty() {
                writeln!(out, "Search:         {}", terms.join(" "))?;
            }
            Ok(())
        }
        AnalysisResult::Failed(reason) => Err(format!("the analysis failed: {reason}").into()),
    }
}

/// Runs the debugger on `dump` and reads its analysis.
pub(crate) fn run(
    debugger: &Debugger,
    dump: &Path,
    symbols: &Path,
    timeout: Duration,
    stop: &dyn Fn() -> bool,
) -> AnalysisResult {
    match debugger.analyze(dump, symbols, timeout, stop) {
        Ok(output) => match DumpAnalysis::parse(&output) {
            Ok(analysis) => AnalysisResult::Analyzed(analysis),
            Err(error) => AnalysisResult::Failed(error.to_string()),
        },
        Err(error) => AnalysisResult::Failed(error.to_string()),
    }
}

/// Where `analyze` keeps downloaded symbols: in the data directory given; in the service's,
/// secured as the service secures it, from an elevated prompt; else in
/// `%LOCALAPPDATA%\blackbox`, since an unelevated prompt can't write `%ProgramData%\blackbox`.
fn symbol_cache(data_dir: Option<PathBuf>) -> Result<PathBuf, Box<dyn Error>> {
    let dir = if data_dir.is_some() || Elevation::current()? == Elevation::Elevated {
        DataLocation::resolve(data_dir, DataUse::Record)?
            .dir()
            .join(SYMBOLS_DIR)
    } else {
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or("LOCALAPPDATA isn't set, so there is nowhere to keep symbols")?;
        local.join("blackbox").join(SYMBOLS_DIR)
    };
    fs::create_dir_all(&dir)
        .map_err(|error| format!("creating {} failed: {error}", dir.display()))?;
    Ok(dir)
}
