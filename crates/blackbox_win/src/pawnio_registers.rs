use std::ptr;
use std::time::Duration;

use blackbox_core::pawnio::{CpuRegisters, LogicalCpu, ModuleFunction, RegisterError, SmnRead};
use windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY;
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadGroupAffinity};

use crate::pawnio_module::PawnioModule;
use crate::pci_bus_mutex::PciBusMutex;
use crate::win_error::WinError;

/// How long an SMN read waits for another program to let go of the PCI bus mutex, as
/// `LibreHardwareMonitor's` `Amd17Cpu.cs` waits, before it skips the read.
const PCI_BUS_WAIT: Duration = Duration::from_millis(10);

/// The processor's registers, read through a `PawnIO` module on the calling thread.
///
/// Neither module takes a processor to read on: `ioctl_read_msr` reads the MSR on whichever
/// processor runs the call, which runs on the calling thread. So a per-core read first moves
/// the thread to that core with `SetThreadGroupAffinity`, as `LibreHardwareMonitor's`
/// `ThreadAffinity.Set` does, and moves it back after.
#[derive(Debug)]
pub(crate) struct PawnioRegisters {
    module: PawnioModule,
    pci_bus: Option<PciBusMutex>,
}

impl PawnioRegisters {
    /// Registers read through `module`, with `pci_bus` taken around SMN reads; without it an
    /// SMN read is refused.
    pub(crate) fn new(module: PawnioModule, pci_bus: Option<PciBusMutex>) -> Self {
        Self { module, pci_bus }
    }
}

impl CpuRegisters for PawnioRegisters {
    fn read_msrs(
        &mut self,
        on: Option<LogicalCpu>,
        msrs: &[u32],
    ) -> Vec<Result<u64, RegisterError>> {
        let moved = match on {
            None => None,
            Some(cpu) => match move_to(cpu) {
                Ok(previous) => Some(previous),
                Err(error) => {
                    let message = format!("moving to processor {cpu} failed: {error}");
                    return msrs
                        .iter()
                        .map(|_| Err(RegisterError::new(message.clone())))
                        .collect();
                }
            },
        };
        let mut values = Vec::with_capacity(msrs.len());
        for &msr in msrs {
            values.push(
                self.module
                    .call(ModuleFunction::ReadMsr, u64::from(msr))
                    .map_err(|error| RegisterError::new(format!("reading MSR {msr:#x}: {error}"))),
            );
        }
        if let Some(previous) = moved
            && let Err(error) = restore(&previous)
        {
            tracing::warn!(%error, "the PawnIO worker couldn't restore its thread's processors");
        }
        values
    }

    fn read_smn(&mut self, addresses: &[u32]) -> SmnRead {
        let Some(pci_bus) = &self.pci_bus else {
            return SmnRead::Read(
                addresses
                    .iter()
                    .map(|_| {
                        Err(RegisterError::new(
                            r"Global\Access_PCI couldn't be opened".to_owned(),
                        ))
                    })
                    .collect(),
            );
        };
        let Some(_held) = pci_bus.take(PCI_BUS_WAIT) else {
            return SmnRead::Busy;
        };
        let mut values = Vec::with_capacity(addresses.len());
        for &address in addresses {
            values.push(
                self.module
                    .call(ModuleFunction::ReadSmn, u64::from(address))
                    .map(|value| u32::try_from(value & 0xffff_ffff).unwrap_or(0))
                    .map_err(|error| {
                        RegisterError::new(format!("reading SMN {address:#x}: {error}"))
                    }),
            );
        }
        SmnRead::Read(values)
    }
}

/// Moves the calling thread to `cpu` alone and returns the processors it could run on before.
#[expect(unsafe_code, reason = "SetThreadGroupAffinity is a Win32 call")]
fn move_to(cpu: LogicalCpu) -> Result<GROUP_AFFINITY, WinError> {
    let wanted = GROUP_AFFINITY {
        Mask: 1 << cpu.number,
        Group: cpu.group,
        Reserved: [0; 3],
    };
    let mut previous = GROUP_AFFINITY::default();
    // SAFETY: The call takes no arguments and returns a pseudo-handle to the calling thread.
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: The pseudo-handle names the calling thread; both structures are valid for the
    // call, which writes the old affinity to `previous`. Moving the calling thread off its
    // processor reschedules it before the call returns.
    let moved = unsafe { SetThreadGroupAffinity(thread, &raw const wanted, &raw mut previous) };
    if moved == 0 {
        return Err(WinError::last("SetThreadGroupAffinity"));
    }
    Ok(previous)
}

/// Lets the calling thread run on `previous` again.
#[expect(unsafe_code, reason = "SetThreadGroupAffinity is a Win32 call")]
fn restore(previous: &GROUP_AFFINITY) -> Result<(), WinError> {
    // SAFETY: The call takes no arguments and returns a pseudo-handle to the calling thread.
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: As in `move_to`; a null output means the old affinity isn't wanted.
    let restored = unsafe { SetThreadGroupAffinity(thread, previous, ptr::null_mut()) };
    if restored == 0 {
        return Err(WinError::last("SetThreadGroupAffinity"));
    }
    Ok(())
}
