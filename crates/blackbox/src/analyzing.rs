use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, io};

use blackbox_core::dumps::{AnalysisResult, DumpAnalysis};
use blackbox_win::{Debugger, DebuggerError, Elevation};

use crate::data_location::{DataLocation, DataUse};
use crate::terminal::Terminal;

/// The symbol cache's folder name in the data directory.
pub(crate) const SYMBOLS_DIR: &str = "symbols";

/// How long the debugger may take on one dump: 5 minutes, enough for a first run that downloads
/// the kernel's symbols.
const ANALYSIS_TIMEOUT: Duration = Duration::from_mins(5);

/// `blackbox analyze`: runs the debugger's analysis on `dump` and prints the fields that name
/// the failure.
pub(crate) fn analyze(
    data_dir: Option<PathBuf>,
    dump: &Path,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    use std::io::Write as _;

    if !dump.is_file() {
        return Err(format!("there is no dump file at {}", dump.display()).into());
    }
    let debugger = Debugger::find().ok_or(
        "no debugger found: dump analysis runs the WinDbg app's cdb.exe; install WinDbg, such as \
         with `winget install Microsoft.WinDbg`",
    )?;
    let symbols = symbol_cache(data_dir)?;
    let mut out = io::stdout().lock();
    if let Some(terminal) = terminal {
        terminal.title(&mut out, "Dump analysis")?;
    }
    Terminal::report(
        terminal,
        &mut out,
        format_args!(
            "Dump:       {}\nDebugger:   {}\nSymbols:    {}\n\
             Analyzing the dump. The first symbol download can take a few minutes.\n",
            dump.display(),
            debugger.path().display(),
            symbols.display()
        ),
    )?;
    out.flush()?;
    let started = Instant::now();
    let result = run(&debugger, dump, &symbols, &|| false);
    writeln!(out, "Took {:.1} s.\n", started.elapsed().as_secs_f64())?;
    match result {
        Ok(AnalysisResult::Analyzed(analysis)) => {
            Terminal::report(terminal, &mut out, &analysis)?;
            let terms = analysis.search_terms();
            if !terms.is_empty() {
                Terminal::report(
                    terminal,
                    &mut out,
                    format_args!("Search:         {}\n", terms.join(" ")),
                )?;
            }
            Ok(())
        }
        Ok(AnalysisResult::Failed(reason)) | Err(reason) => {
            Err(format!("the analysis failed: {reason}").into())
        }
    }
}

/// Runs the debugger on `dump` and reads its analysis, or why the dump gives none. The error is
/// why a later run may give one: the debugger couldn't load the right symbols, as without the
/// network, or didn't finish.
pub(crate) fn run(
    debugger: &Debugger,
    dump: &Path,
    symbols: &Path,
    stop: &dyn Fn() -> bool,
) -> Result<AnalysisResult, String> {
    outcome(debugger.analyze(dump, symbols, ANALYSIS_TIMEOUT, stop))
}

/// The analysis in the debugger's `output`, as [`run`] returns it.
fn outcome(output: Result<String, DebuggerError>) -> Result<AnalysisResult, String> {
    let output = output.map_err(|error| error.to_string())?;
    match DumpAnalysis::parse(&output) {
        Ok(analysis) => Ok(AnalysisResult::Analyzed(analysis)),
        Err(error) if error.wrong_symbols => Err(error.to_string()),
        Err(error) => Ok(AnalysisResult::Failed(error.to_string())),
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

#[cfg(test)]
mod tests {
    use blackbox_core::dumps::AnalysisResult;
    use blackbox_win::DebuggerError;

    #[test]
    fn a_timeout_or_the_wrong_symbols_may_go_away_and_an_unreadable_dump_doesnt() {
        assert!(
            super::outcome(Err(DebuggerError::TimedOut { seconds: 300 })).is_err(),
            "a timeout, as on a first symbol download"
        );
        let offline = "MODULE_NAME: ntdll_wrong_symbols\n\
                       FAILURE_BUCKET_ID:  WRONG_SYMBOLS_X64_TIMESTAMP_560705-010214_A2B84216_\
                       ntdll.wrong.symbols.dll!A2B8421626C000\n";
        assert!(
            super::outcome(Ok(offline.to_owned())).is_err(),
            "the wrong symbols"
        );
        assert!(
            matches!(
                super::outcome(Ok(
                    "Could not open dump file [C:\\a.dmp], Win32 error 0n2\n".to_owned()
                )),
                Ok(AnalysisResult::Failed(_))
            ),
            "an unreadable dump stays unreadable"
        );
    }
}
