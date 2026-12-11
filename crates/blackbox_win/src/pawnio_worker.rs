use std::io;

use blackbox_core::decode::CpuVendor;
use blackbox_core::pawnio::{self, ReadPlan, WorkerStart};

use crate::cpu_facts;
use crate::pawnio_module::{self, PawnioModule};
use crate::pawnio_registers::PawnioRegisters;
use crate::pci_bus_mutex::PciBusMutex;

/// The `PawnIO` modules' release, for `blackbox status`.
const MODULES_RELEASE: &str = "PawnIO.Modules 0.2.12";

/// `blackbox pawnio-worker`: the process the recorder starts to read CPU registers through the
/// `PawnIO` driver, talking over its standard input and output.
///
/// It loads the module for this processor, probes what it can read, writes the handshake, and
/// then answers each request until its input closes. Every driver call happens here, so a call
/// that never returns stalls only this process, which the recorder kills and replaces.
///
/// # Errors
///
/// Returns an error when the pipe to the recorder fails or carries a line that isn't a request.
pub fn run_pawnio_worker() -> io::Result<()> {
    let start = prepare();
    pawnio::worker_loop(start, io::stdin().lock(), io::stdout().lock())
}

fn prepare() -> WorkerStart<PawnioRegisters> {
    let facts = match cpu_facts::cpu_facts() {
        Ok(facts) => facts,
        Err(error) => {
            return WorkerStart::Failed {
                reason: format!("the processor's cores couldn't be listed: {error}"),
            };
        }
    };
    let (blob, module_name) = match facts.vendor {
        CpuVendor::Intel => (pawnio_module::INTEL_MSR, "IntelMSR"),
        CpuVendor::Amd if (0x17..=0x1a).contains(&facts.signature.family()) => {
            (pawnio_module::AMD_FAMILY_17, "AMDFamily17")
        }
        CpuVendor::Amd | CpuVendor::Other(_) => {
            return WorkerStart::Absent {
                reason: format!(
                    "PawnIO CPU readings cover Intel processors and AMD Zen processors (family \
                     17h, 19h and 1Ah); this is {}",
                    facts.brand
                ),
            };
        }
    };
    let module = match PawnioModule::load(blob) {
        Ok(module) => module,
        Err(error) => {
            return WorkerStart::Failed {
                reason: format!(
                    "the PawnIO driver didn't load the {module_name} module from \
                     {MODULES_RELEASE}: {error}"
                ),
            };
        }
    };
    let version = match module.version() {
        Ok(version) => format!("PawnIO {version}"),
        Err(error) => format!("PawnIO of unknown version ({error})"),
    };
    let pci_bus = if facts.vendor == CpuVendor::Amd {
        match PciBusMutex::open() {
            Ok(mutex) => Some(mutex),
            Err(error) => {
                return WorkerStart::Failed {
                    reason: format!(
                        r"the PCI bus mutex Global\Access_PCI couldn't be opened: {error}"
                    ),
                };
            }
        }
    } else {
        None
    };
    let mut registers = PawnioRegisters::new(module, pci_bus);
    let detail = format!(
        "{version}, {module_name} from {MODULES_RELEASE}, {}, {} cores",
        facts.brand,
        facts.cores.len()
    );
    let outcome = ReadPlan::probe(&facts, &mut registers);
    WorkerStart::from_outcome(outcome, detail, registers)
}
