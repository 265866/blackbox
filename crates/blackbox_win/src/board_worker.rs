use std::io;
use std::time::Duration;

use blackbox_core::pawnio::{self, Lane, WorkerLine};
use blackbox_core::superio::Sensors;

use crate::bus_mutex::BusMutex;
use crate::lpc_monitor::LpcMonitor;
use crate::registry;

const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";

#[derive(Debug)]
struct BoardWorker {
    bus: BusMutex,
    monitors: Vec<Monitor>,
    detail: String,
}

#[derive(Debug)]
struct Monitor {
    port: LpcMonitor,
    sensors: Sensors,
}

/// `blackbox board-worker` probes both Super I/O slots. It has its own process, pipes
/// and deadline so that a stuck motherboard read cannot stall CPU sampling.
///
/// # Errors
///
/// Returns an error for malformed requests or a failed pipe.
pub fn run_board_worker() -> io::Result<()> {
    use std::io::Write as _;

    let mut output = io::stdout().lock();
    writeln!(output, "{}", WorkerLine::Header)?;
    let BoardWorker {
        bus,
        mut monitors,
        detail,
    } = match discover() {
        Ok(found) => found,
        Err(reason) => return writeln!(output, "{}", WorkerLine::Failed { reason }),
    };
    if monitors.is_empty() {
        let reason = "no enabled, supported Super I/O monitor found. For other boards, enable HWiNFO shared memory before starting the recorder".to_owned();
        return writeln!(output, "{}", WorkerLine::Absent { reason });
    }
    for Monitor { sensors, .. } in &monitors {
        for channel in sensors.channels() {
            writeln!(output, "{}", WorkerLine::Channel(channel.clone()))?;
        }
    }
    writeln!(output, "{}", WorkerLine::Ready { detail })?;
    output.flush()?;
    pawnio::answer_reads(io::stdin().lock(), output, |lane| {
        if lane != Lane::Slow {
            return Err("the motherboard has only a slow lane".to_owned());
        }
        let guard = bus
            .take(Duration::from_millis(10))
            .ok_or_else(|| "the ISA bus is busy".to_owned())?;
        let mut values = Vec::new();
        for Monitor {
            port: monitor,
            sensors,
        } in &mut monitors
        {
            if monitor.present(&guard) {
                values.extend(sensors.read(|reg| monitor.read(reg, &guard)));
            } else {
                values.resize(values.len() + sensors.channels().len(), None);
            }
        }
        if values.iter().all(Option::is_none) {
            return Err("the motherboard monitors returned no readings".to_owned());
        }
        Ok(values)
    })
}

fn discover() -> Result<BoardWorker, String> {
    let manufacturer = registry::string(BIOS, "BaseBoardManufacturer").unwrap_or_default();
    let product = registry::string(BIOS, "BaseBoardProduct").unwrap_or_default();
    let bus = BusMutex::isa().map_err(|e| e.to_string())?;
    let mut monitors: Vec<Monitor> = Vec::new();
    let mut details = Vec::new();
    let guard = bus
        .take(Duration::from_millis(100))
        .ok_or_else(|| "the ISA bus was busy during motherboard discovery".to_owned())?;
    for slot in [1, 0] {
        let monitor = match LpcMonitor::probe(slot, &guard) {
            Ok(Some(monitor)) => monitor,
            Ok(None) => continue,
            Err(error) => {
                details.push(format!("slot {slot} failed: {error}"));
                continue;
            }
        };
        if monitors
            .iter()
            .any(|other| other.port.base() == monitor.base())
        {
            continue;
        }
        let chip = monitor.chip();
        let Some(sensors) = Sensors::probe(chip, slot, &manufacturer, &product, |reg| {
            monitor.read(reg, &guard)
        }) else {
            continue;
        };
        details.push(format!(
            "slot {slot} {} family (ID {:#06x})",
            chip.name(),
            monitor.id()
        ));
        monitors.push(Monitor {
            port: monitor,
            sensors,
        });
    }
    drop(guard);
    if monitors.is_empty() && !details.is_empty() {
        return Err(details.join(", "));
    }
    monitors.reverse();
    details.reverse();
    details.insert(0, "PawnIO LpcIO, 500 ms".to_owned());
    Ok(BoardWorker {
        bus,
        monitors,
        detail: details.join(", "),
    })
}
