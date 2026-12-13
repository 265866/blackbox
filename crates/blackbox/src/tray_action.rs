use std::error::Error;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, Builder};
use std::time::{Duration, Instant};
use std::{env, io};

use blackbox_core::doctor::ServiceState;
use blackbox_win::{Elevation, Tray, TrayEvent};

use crate::updates::{self, Outcome};

/// The notification icon belongs to the signed-in user, independently of the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayAction {
    Start,
    Stop,
    Enable,
    Disable,
    Status,
    Host,
}

pub(crate) fn enabled() -> io::Result<bool> {
    Tray::at_sign_in()
}

pub(crate) fn run(action: TrayAction) -> Result<(), Box<dyn Error>> {
    use std::io::Write as _;

    let message = apply(action)?;
    if !message.is_empty() {
        writeln!(io::stdout().lock(), "{message}")?;
    }
    Ok(())
}

pub(crate) fn apply(action: TrayAction) -> Result<String, Box<dyn Error>> {
    match action {
        TrayAction::Host => {
            host()?;
            return Ok(String::new());
        }
        TrayAction::Start => start()?,
        TrayAction::Enable => {
            start()?;
            Tray::set_at_sign_in(Some(&env::current_exe()?))?;
        }
        TrayAction::Stop => stop()?,
        TrayAction::Disable => {
            Tray::set_at_sign_in(None)?;
            stop()?;
        }
        TrayAction::Status => {}
    }
    let state = if Tray::running() {
        "running"
    } else {
        "stopped"
    };
    let startup = if enabled()? { "on" } else { "off" };
    Ok(format!("Tray {state}  ·  Start at sign-in {startup}"))
}

const TIMEOUT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(40);

fn start() -> Result<(), Box<dyn Error>> {
    use std::os::windows::process::CommandExt as _;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if Tray::running() {
        return Ok(());
    }
    ordinary_session()?;
    let mut child = Command::new(env::current_exe()?)
        .args(["tray", "host"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + TIMEOUT;
    while !Tray::running() {
        if let Some(status) = child.try_wait()?
            && !status.success()
        {
            return Err(
                format!("the tray couldn't start ({status}). Check Windows Explorer.").into(),
            );
        }
        if Instant::now() >= deadline {
            return Err("the tray didn't register its icon within 5 seconds".into());
        }
        thread::sleep(RETRY);
    }
    Ok(())
}

fn stop() -> Result<(), Box<dyn Error>> {
    Tray::stop()?;
    let deadline = Instant::now() + TIMEOUT;
    while Tray::running() {
        if Instant::now() >= deadline {
            return Err("the tray didn't stop within 5 seconds".into());
        }
        thread::sleep(RETRY);
    }
    Ok(())
}

fn ordinary_session() -> Result<(), Box<dyn Error>> {
    if Elevation::current()? == Elevation::Elevated {
        return Err("start the tray from a non-administrator terminal".into());
    }
    Ok(())
}

fn service_label(service: &ServiceState) -> String {
    match service {
        ServiceState::Running => "Recorder service running".to_owned(),
        ServiceState::NotInstalled => "Recorder service not installed".to_owned(),
        ServiceState::Other(state) => format!("Recorder service {state}"),
        ServiceState::Unknown(_) => "Recorder service unavailable".to_owned(),
    }
}

fn tooltip(note: &str) -> String {
    let service = service_label(&blackbox_win::service_state());
    let mut text = format!("blackbox  ·  {service}");
    if !note.is_empty() {
        text.push('\n');
        text.push_str(note);
    }
    text
}

fn host() -> Result<(), Box<dyn Error>> {
    ordinary_session()?;
    let _lease = updates::session()?;
    let Some(tray) = Tray::open(&tooltip(""))? else {
        return Ok(());
    };
    let (sender, receiver) = mpsc::channel();
    Builder::new()
        .name("tray updates".to_owned())
        .spawn(move || {
            let mut result = updates::startup();
            loop {
                let outcome = result.unwrap_or_else(|_| {
                    Outcome::Message("Update check failed. Open Settings to retry.".to_owned())
                });
                if sender.send(outcome).is_err() {
                    return;
                }
                thread::sleep(Duration::from_hours(24));
                result = updates::periodic();
            }
        })?;
    let mut note = String::new();
    let mut refreshed = Instant::now();
    loop {
        let arguments = match tray.wait()? {
            TrayEvent::Dashboard => "tui",
            TrayEvent::Doctor => "tui --tab doctor",
            TrayEvent::Settings => "tui --tab settings",
            TrayEvent::Quit => return Ok(()),
            TrayEvent::Tick => {
                if updates::installing() {
                    return Ok(());
                }
                match receiver.try_recv() {
                    Ok(Outcome::Installing(_)) => return Ok(()),
                    Ok(Outcome::Message(message)) => note = message,
                    Err(_) if refreshed.elapsed() < Duration::from_secs(5) => continue,
                    Err(_) => {}
                }
                if let Err(error) = tray.refresh(&tooltip(&note)) {
                    tracing::warn!(%error, "retrying the tray icon when Explorer returns");
                }
                refreshed = Instant::now();
                continue;
            }
        };
        if let Err(error) = tray.launch(arguments) {
            note = format!("Couldn't open the terminal ({error})");
            tray.refresh(&tooltip(&note))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use blackbox_core::doctor::ServiceState;

    #[test]
    fn tooltip_reports_service_state_without_claiming_sensor_health() {
        for (state, label) in [
            (ServiceState::Running, "running"),
            (ServiceState::NotInstalled, "not installed"),
            (ServiceState::Other("stopping".to_owned()), "stopping"),
            (ServiceState::Unknown("details".to_owned()), "unavailable"),
        ] {
            assert_eq!(
                super::service_label(&state),
                format!("Recorder service {label}"),
                "service status for {state:?}"
            );
        }
    }
}
