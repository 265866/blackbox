use std::io::{self, BufRead, Write};

use crate::pawnio::cpu_registers::CpuRegisters;
use crate::pawnio::read_plan::{PlanOutcome, ReadPlan};
use crate::pawnio::worker_line::WorkerLine;
use crate::pawnio::worker_request::WorkerRequest;

/// How the `PawnIO` worker starts: with a plan and the registers to read it through, or with the
/// reason it has nothing to read.
#[derive(Debug)]
pub enum WorkerStart<R> {
    /// It reads `plan` through `registers`; `detail` goes on the `ready` line, such as the
    /// driver and module versions.
    Ready {
        /// What to read.
        plan: ReadPlan,
        /// What it found, for `blackbox status`.
        detail: String,
        /// The registers, through the driver.
        registers: R,
    },
    /// Nothing to read here, such as a processor from another vendor.
    Absent {
        /// What is missing.
        reason: String,
    },
    /// It should work here but doesn't, such as a module the driver refused to load.
    Failed {
        /// What failed.
        reason: String,
    },
}

impl<R> WorkerStart<R> {
    /// The start a probe's `outcome` gives, reading through `registers` when it found a plan.
    pub fn from_outcome(outcome: PlanOutcome, detail: String, registers: R) -> Self {
        match outcome {
            PlanOutcome::Ready(plan) => Self::Ready {
                plan,
                detail,
                registers,
            },
            PlanOutcome::Absent { reason } => Self::Absent { reason },
            PlanOutcome::Failed { reason } => Self::Failed { reason },
        }
    }
}

/// The `PawnIO` worker's side of the protocol: writes the handshake for `start` to `output`,
/// then answers each request on `input` by reading its lane, until `input` ends, which it
/// does when the recorder closes the pipe or exits.
///
/// # Errors
///
/// Returns an error when `input` or `output` fails, or `input` holds a line that isn't a
/// request, after which the worker exits and the recorder starts a new one.
pub fn worker_loop<R: CpuRegisters>(
    start: WorkerStart<R>,
    input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    write_line(&mut output, &WorkerLine::Header)?;
    let (mut plan, detail, mut registers) = match start {
        WorkerStart::Ready {
            plan,
            detail,
            registers,
        } => (plan, detail, registers),
        WorkerStart::Absent { reason } => {
            return write_line(&mut output, &WorkerLine::Absent { reason });
        }
        WorkerStart::Failed { reason } => {
            return write_line(&mut output, &WorkerLine::Failed { reason });
        }
    };
    for channel in plan.channels() {
        write_line(&mut output, &WorkerLine::Channel(channel.clone()))?;
    }
    write_line(&mut output, &WorkerLine::Ready { detail })?;
    for line in input.lines() {
        let text = line?;
        let WorkerRequest::Read(lane) = WorkerRequest::parse(&text)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let answer = match plan.read(lane, &mut registers) {
            Ok(values) => WorkerLine::Values { lane, values },
            Err(error) => WorkerLine::Error {
                lane,
                reason: error.to_string(),
            },
        };
        write_line(&mut output, &answer)?;
    }
    Ok(())
}

fn write_line(output: &mut impl Write, line: &WorkerLine) -> io::Result<()> {
    writeln!(output, "{line}")?;
    output.flush()
}
