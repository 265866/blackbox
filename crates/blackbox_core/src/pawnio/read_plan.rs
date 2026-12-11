use crate::channel::Prominence;
use crate::decode::CpuVendor;
use crate::pawnio::ccd_layout::CcdLayout;
use crate::pawnio::ccd_temperature::CcdTemperature;
use crate::pawnio::cpu_facts::CpuFacts;
use crate::pawnio::cpu_registers::{CpuRegisters, RegisterError, SmnRead};
use crate::pawnio::intel_msr::IntelMsr;
use crate::pawnio::lane::Lane;
use crate::pawnio::limit_reason::{LimitReason, PERF_LIMIT_REASONS, RING_LIMIT_REASONS};
use crate::pawnio::logical_cpu::LogicalCpu;
use crate::pawnio::planned_channel::PlannedChannel;
use crate::pawnio::reported_temperature::ReportedTemperature;
use crate::pawnio::tctl_offset::TctlOffset;
use crate::unit::Unit;

/// How many times a probe asks for the PCI bus mutex before it gives up.
const SMN_PROBE_TRIES: usize = 5;

/// What the worker found it can read on this processor, and how to read it.
///
/// [`ReadPlan::probe`] reads each register once and keeps the channels whose register gave a
/// value, so a register a model lacks, or the module refuses, is left out rather than recorded
/// as a gap forever.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadPlan {
    kind: PlanKind,
    channels: Vec<PlannedChannel>,
}

/// What probing found.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanOutcome {
    /// Something to read.
    Ready(ReadPlan),
    /// Nothing to read on this processor, which isn't a fault, such as a processor from
    /// another vendor.
    Absent {
        /// What is missing.
        reason: String,
    },
    /// It should work here but didn't.
    Failed {
        /// What failed.
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum PlanKind {
    Intel(IntelPlan),
    Amd(AmdPlan),
}

#[derive(Debug, Clone, PartialEq)]
struct IntelPlan {
    /// `TjMax` for the package temperature, when the package sensor reads.
    package_tj_max: Option<u8>,
    perf_limits: LimitRegister,
    ring_limits: LimitRegister,
    cores: Vec<IntelCore>,
}

/// Whether a limit-reasons register is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LimitRegister {
    Read,
    Skipped,
}

#[derive(Debug, Clone, PartialEq)]
struct IntelCore {
    cpu: LogicalCpu,
    /// The core's `TjMax`, when its temperature is recorded.
    tj_max: Option<u8>,
    vid: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct AmdPlan {
    /// The Tctl register first, then each CCD's that read valid.
    addresses: Vec<u32>,
    tdie_offset: Option<f64>,
    /// The values of the last read that got the PCI bus mutex, repeated while another program
    /// holds it, so they age rather than vanish.
    last: Vec<Option<f64>>,
}

impl ReadPlan {
    /// Probes the processor `facts` describes through `registers`.
    pub fn probe(facts: &CpuFacts, registers: &mut impl CpuRegisters) -> PlanOutcome {
        match facts.vendor {
            CpuVendor::Intel => probe_intel(facts, registers),
            CpuVendor::Amd => probe_amd(facts, registers),
            CpuVendor::Other(_) => PlanOutcome::Absent {
                reason: format!(
                    "PawnIO CPU readings cover Intel processors and AMD Zen processors; this is \
                     {}",
                    facts.brand
                ),
            },
        }
    }

    /// The channels, those of the fast lane first, each lane in the order its reads fill them.
    #[must_use]
    pub fn channels(&self) -> &[PlannedChannel] {
        &self.channels
    }

    /// The number of channels `lane` reads.
    #[must_use]
    pub fn count(&self, lane: Lane) -> usize {
        self.channels
            .iter()
            .filter(|channel| channel.lane == lane)
            .count()
    }

    /// Reads every channel of `lane` once, in channel order. A register that couldn't be read
    /// leaves its channels `None`.
    ///
    /// # Errors
    ///
    /// Returns an error when the lane has registers and every one of them failed, as when the
    /// driver stops answering.
    pub fn read(
        &mut self,
        lane: Lane,
        registers: &mut impl CpuRegisters,
    ) -> Result<Vec<Option<f64>>, RegisterError> {
        match &mut self.kind {
            PlanKind::Intel(plan) => match lane {
                Lane::Fast => plan.read_package(registers),
                Lane::Slow => plan.read_cores(registers),
            },
            PlanKind::Amd(plan) => match lane {
                Lane::Fast => plan.read(registers),
                Lane::Slow => Ok(Vec::new()),
            },
        }
    }
}

fn probe_intel(facts: &CpuFacts, registers: &mut impl CpuRegisters) -> PlanOutcome {
    let family_6 = facts.signature.family() == 6;
    let mut package = registers
        .read_msrs(
            None,
            &[
                IntelMsr::TemperatureTarget.address(),
                IntelMsr::PackageThermStatus.address(),
                IntelMsr::PerfLimitReasons.address(),
                IntelMsr::RingPerfLimitReasons.address(),
            ],
        )
        .into_iter();
    let tj_max = next_value(&mut package).and_then(IntelMsr::tj_max);
    let package_readable = next_value(&mut package)
        .and_then(IntelMsr::digital_readout)
        .is_some();
    let limits = |value: Option<u64>| {
        if family_6 && value.is_some() {
            LimitRegister::Read
        } else {
            LimitRegister::Skipped
        }
    };
    let perf_limits = limits(next_value(&mut package));
    let ring_limits = limits(next_value(&mut package));
    let mut cores = Vec::with_capacity(facts.cores.len());
    for &cpu in &facts.cores {
        let mut values = registers
            .read_msrs(
                Some(cpu),
                &[
                    IntelMsr::TemperatureTarget.address(),
                    IntelMsr::ThermStatus.address(),
                    IntelMsr::PerfStatus.address(),
                ],
            )
            .into_iter();
        let core_tj_max = next_value(&mut values)
            .and_then(IntelMsr::tj_max)
            .or(tj_max);
        let readable = next_value(&mut values)
            .and_then(IntelMsr::digital_readout)
            .is_some();
        let vid = family_6
            && next_value(&mut values)
                .and_then(IntelMsr::vid_volts)
                .is_some();
        cores.push(IntelCore {
            cpu,
            tj_max: core_tj_max.filter(|_| readable),
            vid,
        });
    }
    let plan = IntelPlan {
        package_tj_max: tj_max.filter(|_| package_readable),
        perf_limits,
        ring_limits,
        cores,
    };
    let channels = plan.channels();
    if channels.is_empty() {
        return PlanOutcome::Absent {
            reason: format!(
                "{} answered none of the thermal registers blackbox reads",
                facts.brand
            ),
        };
    }
    PlanOutcome::Ready(ReadPlan {
        kind: PlanKind::Intel(plan),
        channels,
    })
}

fn next_value(values: &mut impl Iterator<Item = Result<u64, RegisterError>>) -> Option<u64> {
    values.next().and_then(Result::ok)
}

impl IntelPlan {
    fn channels(&self) -> Vec<PlannedChannel> {
        let mut channels = Vec::new();
        if self.package_tj_max.is_some() {
            channels.push(planned(
                Lane::Fast,
                Unit::Celsius,
                Prominence::Summary,
                "cpu.package.temperature".to_owned(),
            ));
        }
        for (register, reasons, prefix) in [
            (
                self.perf_limits,
                &PERF_LIMIT_REASONS[..],
                "cpu.limit_reasons",
            ),
            (
                self.ring_limits,
                &RING_LIMIT_REASONS[..],
                "cpu.ring.limit_reasons",
            ),
        ] {
            if register == LimitRegister::Read {
                for reason in reasons {
                    channels.push(planned(
                        Lane::Fast,
                        Unit::Count,
                        Prominence::Detail,
                        format!("{prefix}.{}", reason.name),
                    ));
                }
            }
        }
        for core in &self.cores {
            if core.tj_max.is_some() {
                channels.push(planned(
                    Lane::Slow,
                    Unit::Celsius,
                    Prominence::Detail,
                    format!("cpu.{}.temperature", core.cpu),
                ));
            }
            if core.vid {
                channels.push(planned(
                    Lane::Slow,
                    Unit::Volts,
                    Prominence::Detail,
                    format!("cpu.{}.vid", core.cpu),
                ));
            }
        }
        channels
    }

    fn read_package(
        &self,
        registers: &mut impl CpuRegisters,
    ) -> Result<Vec<Option<f64>>, RegisterError> {
        let mut msrs = Vec::with_capacity(3);
        if self.package_tj_max.is_some() {
            msrs.push(IntelMsr::PackageThermStatus.address());
        }
        if self.perf_limits == LimitRegister::Read {
            msrs.push(IntelMsr::PerfLimitReasons.address());
        }
        if self.ring_limits == LimitRegister::Read {
            msrs.push(IntelMsr::RingPerfLimitReasons.address());
        }
        if msrs.is_empty() {
            return Ok(Vec::new());
        }
        let results = registers.read_msrs(None, &msrs);
        let error = all_failed(&results);
        let mut results = results.into_iter();
        let mut values = Vec::new();
        if let Some(tj_max) = self.package_tj_max {
            let readout = next_value(&mut results).and_then(IntelMsr::digital_readout);
            values.push(readout.map(|readout| IntelMsr::temperature(tj_max, readout)));
        }
        for (register, reasons) in [
            (self.perf_limits, &PERF_LIMIT_REASONS[..]),
            (self.ring_limits, &RING_LIMIT_REASONS[..]),
        ] {
            if register == LimitRegister::Read {
                push_reasons(&mut values, reasons, next_value(&mut results));
            }
        }
        match error {
            Some(error) => Err(error),
            None => Ok(values),
        }
    }

    fn read_cores(
        &self,
        registers: &mut impl CpuRegisters,
    ) -> Result<Vec<Option<f64>>, RegisterError> {
        let mut values = Vec::new();
        let mut first_error = None;
        let mut any_read = false;
        for core in &self.cores {
            let mut msrs = Vec::with_capacity(2);
            if core.tj_max.is_some() {
                msrs.push(IntelMsr::ThermStatus.address());
            }
            if core.vid {
                msrs.push(IntelMsr::PerfStatus.address());
            }
            if msrs.is_empty() {
                continue;
            }
            let results = registers.read_msrs(Some(core.cpu), &msrs);
            match all_failed(&results) {
                Some(error) => {
                    first_error.get_or_insert(error);
                }
                None => any_read = true,
            }
            let mut results = results.into_iter();
            if let Some(tj_max) = core.tj_max {
                let readout = next_value(&mut results).and_then(IntelMsr::digital_readout);
                values.push(readout.map(|readout| IntelMsr::temperature(tj_max, readout)));
            }
            if core.vid {
                values.push(next_value(&mut results).and_then(IntelMsr::vid_volts));
            }
        }
        match first_error {
            Some(error) if !any_read => Err(error),
            _ => Ok(values),
        }
    }
}

fn push_reasons(values: &mut Vec<Option<f64>>, reasons: &[LimitReason], raw: Option<u64>) {
    for reason in reasons {
        values.push(raw.map(|raw| reason.value(raw)));
    }
}

/// The first error when every result in `results` is one, or `None` when any succeeded.
fn all_failed<T>(results: &[Result<T, RegisterError>]) -> Option<RegisterError> {
    if results.iter().any(Result::is_ok) {
        return None;
    }
    results
        .iter()
        .find_map(|result| result.as_ref().err().cloned())
}

fn probe_amd(facts: &CpuFacts, registers: &mut impl CpuRegisters) -> PlanOutcome {
    let family = facts.signature.family();
    if !(0x17..=0x1a).contains(&family) {
        return PlanOutcome::Absent {
            reason: format!(
                "PawnIO CPU readings cover AMD Zen processors (family 17h, 19h and 1Ah); {} is \
                 family {family:#x}",
                facts.brand
            ),
        };
    }
    let layout = CcdLayout::of(family, facts.signature.model());
    let mut addresses = vec![ReportedTemperature::ADDRESS];
    if let Some(layout) = layout {
        for index in 0..layout.max {
            addresses.push(layout.address(index));
        }
    }
    let Some(results) = read_smn_waiting(registers, &addresses) else {
        return PlanOutcome::Failed {
            reason: r"another program held the PCI bus mutex Global\Access_PCI through every try"
                .to_owned(),
        };
    };
    let mut results = results.into_iter();
    let tctl = results.next().and_then(Result::ok);
    let mut kept = Vec::new();
    let mut ccds = Vec::new();
    for (index, (address, result)) in addresses.iter().skip(1).zip(results).enumerate() {
        if let Ok(raw) = result
            && CcdTemperature(raw).celsius().is_some()
        {
            kept.push(*address);
            ccds.push(index);
        }
    }
    if tctl.is_none() {
        return PlanOutcome::Failed {
            reason: "the Tctl register couldn't be read through the AMDFamily17 module".to_owned(),
        };
    }
    let tdie_offset = TctlOffset::of(family, &facts.brand).map(|offset| offset.celsius);
    let mut channels = vec![planned(
        Lane::Fast,
        Unit::Celsius,
        if tdie_offset.is_some() {
            Prominence::Detail
        } else {
            Prominence::Summary
        },
        "cpu.tctl".to_owned(),
    )];
    if tdie_offset.is_some() {
        channels.push(planned(
            Lane::Fast,
            Unit::Celsius,
            Prominence::Summary,
            "cpu.tdie".to_owned(),
        ));
    }
    for index in &ccds {
        channels.push(planned(
            Lane::Fast,
            Unit::Celsius,
            Prominence::Detail,
            format!("cpu.ccd{index}.temperature"),
        ));
    }
    let mut plan = AmdPlan {
        addresses: [ReportedTemperature::ADDRESS]
            .into_iter()
            .chain(kept)
            .collect(),
        tdie_offset,
        last: Vec::new(),
    };
    plan.last = vec![None; channels.len()];
    PlanOutcome::Ready(ReadPlan {
        kind: PlanKind::Amd(plan),
        channels,
    })
}

/// Reads `addresses`, asking again while another program holds the PCI bus mutex, up to
/// [`SMN_PROBE_TRIES`] times.
fn read_smn_waiting(
    registers: &mut impl CpuRegisters,
    addresses: &[u32],
) -> Option<Vec<Result<u32, RegisterError>>> {
    for _ in 0..SMN_PROBE_TRIES {
        if let SmnRead::Read(results) = registers.read_smn(addresses) {
            return Some(results);
        }
    }
    None
}

impl AmdPlan {
    fn read(
        &mut self,
        registers: &mut impl CpuRegisters,
    ) -> Result<Vec<Option<f64>>, RegisterError> {
        let results = match registers.read_smn(&self.addresses) {
            SmnRead::Busy => return Ok(self.last.clone()),
            SmnRead::Read(results) => results,
        };
        if let Some(error) = all_failed(&results) {
            return Err(error);
        }
        let mut results = results.into_iter();
        let tctl = results
            .next()
            .and_then(Result::ok)
            .map(|raw| ReportedTemperature(raw).tctl());
        let mut values = vec![tctl];
        if let Some(offset) = self.tdie_offset {
            values.push(tctl.map(|tctl| tctl - offset));
        }
        for result in results {
            values.push(result.ok().and_then(|raw| CcdTemperature(raw).celsius()));
        }
        self.last.clone_from(&values);
        Ok(values)
    }
}

fn planned(lane: Lane, unit: Unit, prominence: Prominence, key: String) -> PlannedChannel {
    PlannedChannel {
        lane,
        unit,
        prominence,
        key,
    }
}
