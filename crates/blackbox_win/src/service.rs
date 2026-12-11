use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use blackbox_core::STOP_DEADLINE;
use blackbox_core::doctor::ServiceState as InstalledService;
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_dispatcher;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;

use crate::service_exit::ServiceExit;
use crate::stop_event::StopEvent;

/// The service's name in the service control manager.
pub const SERVICE_NAME: &str = "blackbox";

const DISPLAY_NAME: &str = "blackbox hardware recorder";

const DESCRIPTION: &str = "Records hardware sensors every 100 ms into a ring on disk, so the \
    seconds before a crash, freeze or power loss can be read after the next boot.";

/// How long `uninstall` waits for the service to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

/// The work the service does until its stop event is signaled. The dispatcher calls it on a
/// thread of its own, so it is kept here for the entry point `define_windows_service!` writes.
type ServiceBody = fn(&StopEvent) -> ServiceExit;

static SERVICE_BODY: OnceLock<ServiceBody> = OnceLock::new();

/// The handle the stop request reports the service stopping through, set once the control
/// handler is registered.
static STATUS: OnceLock<ServiceStatusHandle> = OnceLock::new();

/// How long the service control manager is told a stop may take: the wait for the source
/// workers plus time for the final commit and the clean-shutdown marker.
const STOP_WAIT_HINT: Duration = STOP_DEADLINE.saturating_add(Duration::from_secs(3));

/// Connects to the service control manager and runs `body` as the service until it is
/// stopped. Returns once the service has stopped.
///
/// # Errors
///
/// Returns an error when the process wasn't started by the service control manager, as when
/// `blackbox service` runs from a prompt.
pub fn run_service(body: ServiceBody) -> Result<(), windows_service::Error> {
    if SERVICE_BODY.set(body).is_err() {
        tracing::warn!("the service dispatcher started twice; keeping the first body");
    }
    windows_service::define_windows_service!(ffi_service_main, service_main);
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
}

/// The service's main function, which the dispatcher calls with the start arguments.
fn service_main(_arguments: Vec<OsString>) {
    if let Err(error) = serve() {
        tracing::error!(%error, "the service failed to report its state");
    }
}

fn serve() -> Result<(), windows_service::Error> {
    let stop =
        StopEvent::try_new().map_err(|error| windows_service::Error::Winapi(error.into_io()))?;
    let handler_stop = stop
        .try_clone()
        .map_err(|error| windows_service::Error::Winapi(error.into_io()))?;
    let status = service_control_handler::register(SERVICE_NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Preshutdown | ServiceControl::Shutdown => {
            if let Some(status) = STATUS.get() {
                let mut pending = state(
                    ServiceState::StopPending,
                    ServiceControlAccept::empty(),
                    ServiceExitCode::Win32(0),
                );
                pending.checkpoint = 1;
                pending.wait_hint = STOP_WAIT_HINT;
                if let Err(error) = status.set_service_status(pending) {
                    tracing::error!(%error, "the service couldn't report that it is stopping");
                }
            }
            if let Err(error) = handler_stop.signal() {
                tracing::error!(%error, "the stop request couldn't be passed on");
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Continue
        | ServiceControl::NetBindAdd
        | ServiceControl::NetBindDisable
        | ServiceControl::NetBindEnable
        | ServiceControl::NetBindRemove
        | ServiceControl::ParamChange
        | ServiceControl::Pause
        | ServiceControl::HardwareProfileChange(_)
        | ServiceControl::PowerEvent(_)
        | ServiceControl::SessionChange(_)
        | ServiceControl::TimeChange
        | ServiceControl::TriggerEvent
        | ServiceControl::UserEvent(_)
        | _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    if STATUS.set(status).is_err() {
        tracing::warn!("the service registered its control handler twice");
    }
    status.set_service_status(state(
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN,
        ServiceExitCode::Win32(0),
    ))?;
    let exit = SERVICE_BODY
        .get()
        .map_or(ServiceExit::Failure, |body| body(&stop));
    let code = match exit {
        ServiceExit::Success => ServiceExitCode::Win32(0),
        ServiceExit::Failure => ServiceExitCode::ServiceSpecific(1),
    };
    status.set_service_status(state(
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        code,
    ))
}

fn state(
    current_state: ServiceState,
    controls_accepted: ServiceControlAccept,
    exit_code: ServiceExitCode,
) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted,
        exit_code,
        checkpoint: 0,
        wait_hint: Duration::ZERO,
        process_id: None,
    }
}

/// Registers `executable` as an automatic service running `executable service` as
/// `LocalSystem`, restarted 5 s after a failure, a crash or an exit that reports an error alike,
/// and starts it. Needs an elevated process.
///
/// # Errors
///
/// Returns the service control manager's error, such as access denied when not elevated or
/// the service already existing.
pub fn install_service(executable: &Path) -> Result<(), windows_service::Error> {
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let info = ServiceInfo {
        name: SERVICE_NAME.into(),
        display_name: DISPLAY_NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: executable.to_owned(),
        launch_arguments: vec!["service".into()],
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    };
    let service = manager.create_service(
        &info,
        ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::QUERY_STATUS,
    )?;
    service.set_description(DESCRIPTION)?;
    let restart = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(5),
    };
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_hours(24)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart.clone(), restart.clone(), restart]),
    })?;
    service.set_failure_actions_on_non_crash_failures(true)?;
    service.start::<&str>(&[])
}

/// Stops the service if it runs and removes it, and returns whether there was one to remove.
/// Needs an elevated process.
///
/// # Errors
///
/// Returns the service control manager's error, such as access denied when not elevated.
pub fn uninstall_service() -> Result<bool, windows_service::Error> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let service = match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
    ) {
        Ok(service) => service,
        Err(error) => {
            if let windows_service::Error::Winapi(io_error) = &error
                && io_error.raw_os_error() == i32::try_from(ERROR_SERVICE_DOES_NOT_EXIST).ok()
            {
                return Ok(false);
            }
            return Err(error);
        }
    };
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop()?;
        let deadline = Instant::now() + STOP_TIMEOUT;
        while service.query_status()?.current_state != ServiceState::Stopped
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(200));
        }
    }
    service.delete()?;
    Ok(true)
}

/// The blackbox service's state, which any account may ask the service control manager.
#[must_use]
pub fn service_state() -> InstalledService {
    let manager = match ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    {
        Ok(manager) => manager,
        Err(error) => return InstalledService::Unknown(error.to_string()),
    };
    let service = match manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
        Ok(service) => service,
        Err(error) => {
            if let windows_service::Error::Winapi(io_error) = &error
                && io_error.raw_os_error() == i32::try_from(ERROR_SERVICE_DOES_NOT_EXIST).ok()
            {
                return InstalledService::NotInstalled;
            }
            return InstalledService::Unknown(error.to_string());
        }
    };
    match service.query_status() {
        Ok(status) => match status.current_state {
            ServiceState::Running => InstalledService::Running,
            ServiceState::Stopped => InstalledService::Other("stopped".to_owned()),
            ServiceState::StartPending => InstalledService::Other("starting".to_owned()),
            ServiceState::StopPending => InstalledService::Other("stopping".to_owned()),
            ServiceState::Paused => InstalledService::Other("paused".to_owned()),
            ServiceState::PausePending => InstalledService::Other("pausing".to_owned()),
            ServiceState::ContinuePending => InstalledService::Other("resuming".to_owned()),
        },
        Err(error) => InstalledService::Unknown(error.to_string()),
    }
}
