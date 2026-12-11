//! `blackbox`: Records hardware sensors and Windows crash evidence in the background, so you can see what happened before a crash, freeze or sudden shutdown.

mod analyzing;
#[cfg_attr(
    dylint_lib = "trellis_lints",
    expect(
        file_named_after_item,
        reason = "the module is the archive thread, its spawn and join functions; ArchiveStart \
                  is only what the thread starts from"
    )
)]
mod archiving;
mod capture;
mod data_location;
mod decoding;
mod doctoring;
mod incident_reading;
mod invocation;
mod logging;
mod reading;
mod recording;
mod service_setup;

use std::ffi::OsString;
use std::process::ExitCode;
use std::{env, io};

use invocation::Invocation;

fn main() -> ExitCode {
    use std::io::Write as _;

    let arguments: Vec<OsString> = env::args_os().collect();
    let invocation = match Invocation::parse(arguments) {
        Ok(invocation) => invocation,
        Err(error) => {
            let printed = error.print();
            let code = u8::try_from(error.exit_code()).unwrap_or(2);
            return if printed.is_ok() {
                ExitCode::from(code)
            } else {
                ExitCode::FAILURE
            };
        }
    };
    let result = match invocation {
        Invocation::Run { data_dir, duration } => recording::run(data_dir, duration),
        Invocation::Service => blackbox_win::run_service(recording::serve).map_err(|error| {
            format!(
                "`blackbox service` is the entry point the service control manager starts; \
                 use `blackbox install` to set the service up, or `blackbox run` to record \
                 in the foreground ({error})"
            )
            .into()
        }),
        Invocation::PawnioWorker => blackbox_win::run_pawnio_worker()
            .map_err(|error| format!("the PawnIO worker stopped: {error}").into()),
        Invocation::Install => service_setup::install(),
        Invocation::Uninstall => service_setup::uninstall(),
        Invocation::Status { data_dir } => reading::status(data_dir),
        Invocation::Decode { since, output } => decoding::decode(since, output),
        Invocation::Incidents { data_dir, since } => incident_reading::incidents(data_dir, since),
        Invocation::Show { data_dir, id } => incident_reading::show(data_dir, id),
        Invocation::Doctor { data_dir, action } => doctoring::doctor(data_dir, action),
        Invocation::Analyze { data_dir, dump } => analyzing::analyze(data_dir, &dump),
        Invocation::Tail {
            data_dir,
            seconds,
            columns,
            ages,
        } => reading::tail(data_dir, seconds, columns, ages),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if writeln!(io::stderr().lock(), "error: {error}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::FAILURE
        }
    }
}
