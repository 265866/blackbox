//! CPU registers read through the `PawnIO` driver: what to read on each processor, how each
//! register decodes, and the line protocol between the recorder and its `PawnIO` worker process.
//!
//! `PawnIO` is a signed driver the user installs; it runs small signed modules that each allow a
//! fixed list of reads. The CPU worker loads `IntelMSR` or `AMDFamily17` from
//! `PawnIO.Modules` 0.2.12, and calls only their read functions, which [`ModuleFunction`] lists.
//! The worker process does every driver call, so a read that never returns stalls only that
//! process, which the recorder can kill and start again.
//!
//! Nothing here touches the driver. `blackbox_win` implements [`CpuRegisters`] on top of it;
//! the tests here use stand-ins.

mod ccd_layout;
mod ccd_temperature;
mod cpu_facts;
mod cpu_registers;
mod handshake;
mod intel_msr;
mod lane;
mod limit_reason;
mod logical_cpu;
mod pawnio_ioctl;
mod planned_channel;
mod read_plan;
mod reported_temperature;
mod tctl_offset;
mod wire_error;
mod worker_line;
mod worker_loop;
mod worker_request;

pub use cpu_facts::CpuFacts;
pub use cpu_registers::{CpuRegisters, RegisterError, SmnRead};
pub use handshake::{Handshake, HandshakeReader};
pub use lane::Lane;
pub use logical_cpu::{LogicalCpu, ProcessorInfoError};
pub use pawnio_ioctl::{ModuleFunction, PawnioIoctl, PawnioVersion};
pub use planned_channel::PlannedChannel;
pub use read_plan::{PlanOutcome, ReadPlan};
pub use wire_error::WireError;
pub use worker_line::WorkerLine;
pub use worker_loop::{WorkerStart, answer_reads, worker_loop};
pub use worker_request::WorkerRequest;

#[cfg(test)]
mod tests;
