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
mod sensor_window;
mod service_setup;
mod status_view;
mod terminal;
mod tray_action;
mod tui;
mod updates;

use std::ffi::OsString;
use std::process::ExitCode;
use std::{env, io};

use invocation::{DecodeOutput, Invocation};
use terminal::{Terminal, Tone};

fn main() -> ExitCode {
    use std::io::{IsTerminal as _, Write as _};

    let mut arguments: Vec<OsString> = env::args_os().collect();
    if arguments.len() == 1 && io::stdin().is_terminal() && io::stdout().is_terminal() {
        arguments.push("tui".into());
    }
    let terminal = Terminal::detect(&arguments);
    let invocation = match Invocation::parse(arguments) {
        Ok(invocation) => invocation,
        Err(error) => return terminal::print_usage(terminal, &error),
    };
    let diagnostics = terminal.filter(|view| {
        (io::stderr().is_terminal() || view.forced())
            && !matches!(
                invocation,
                Invocation::Service
                    | Invocation::BoardWorker
                    | Invocation::PawnioWorker
                    | Invocation::Decode {
                        output: DecodeOutput::Json,
                        ..
                    }
            )
    });
    let result = match invocation {
        Invocation::Dashboard {
            data_dir,
            tab,
            color,
        } => tui::run(data_dir, tab, color),
        Invocation::Sensors { data_dir, filter } => {
            sensor_window::print(data_dir, &filter, terminal)
        }
        Invocation::Tray(action) => tray_action::run(action),
        Invocation::Update(action) => action.run(),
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
        Invocation::BoardWorker => blackbox_win::run_board_worker()
            .map_err(|error| format!("the board worker stopped: {error}").into()),
        Invocation::Install => service_setup::install(),
        Invocation::Uninstall => service_setup::uninstall(),
        Invocation::Status { data_dir, view } => reading::status(data_dir, view, terminal),
        Invocation::Decode { since, output } => decoding::decode(since, output, terminal),
        Invocation::Incidents {
            data_dir,
            since,
            filter,
        } => incident_reading::incidents(data_dir, since, filter.as_deref(), terminal),
        Invocation::Show {
            data_dir,
            id,
            columns,
            samples,
        } => incident_reading::show(data_dir, id, columns, samples, terminal),
        Invocation::Doctor { data_dir, action } => doctoring::doctor(data_dir, action, terminal),
        Invocation::Analyze { data_dir, dump } => analyzing::analyze(data_dir, &dump, terminal),
        Invocation::Tail {
            data_dir,
            seconds,
            columns,
            ages,
        } => reading::tail(data_dir, seconds, columns, ages, terminal),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut out = io::stderr().lock();
            let printed = if let Some(terminal) = diagnostics {
                let label = terminal.paint(Tone::Error, "error");
                writeln!(out, "\n  {label}")
                    .and_then(|()| Terminal::report(diagnostics, &mut out, error))
            } else {
                writeln!(out, "error: {error}")
            };
            if printed.is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::FAILURE
        }
    }
}
