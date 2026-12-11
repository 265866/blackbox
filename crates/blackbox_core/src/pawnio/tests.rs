use std::collections::HashMap;

use crate::channel::Prominence;
use crate::decode::{CpuSignature, CpuVendor};
use crate::pawnio::{
    self, CpuFacts, CpuRegisters, Handshake, HandshakeReader, Lane, LogicalCpu, PlanOutcome,
    ReadPlan, RegisterError, SmnRead, WorkerLine, WorkerStart,
};
use crate::unit::Unit;

/// Registers that answer from tables, as a processor would through `PawnIO`.
#[derive(Debug, Default)]
struct FakeRegisters {
    /// MSR values by the processor they are read on (`None` for any) and address. A missing
    /// entry is refused, as the module refuses an MSR it doesn't allow.
    msrs: HashMap<MsrKey, u64>,
    smn: HashMap<u32, u32>,
    /// SMN batches to answer `Busy` before reading.
    busy: usize,
    /// Every processor a batch of MSR reads moved to.
    moved_to: Vec<Option<LogicalCpu>>,
}

/// An MSR read on a processor, or on any when `on` is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MsrKey {
    on: Option<LogicalCpu>,
    msr: u32,
}

fn key(on: Option<LogicalCpu>, msr: u32) -> MsrKey {
    MsrKey { on, msr }
}

impl CpuRegisters for FakeRegisters {
    fn read_msrs(
        &mut self,
        on: Option<LogicalCpu>,
        msrs: &[u32],
    ) -> Vec<Result<u64, RegisterError>> {
        self.moved_to.push(on);
        let mut values = Vec::new();
        for &msr in msrs {
            values.push(
                self.msrs
                    .get(&key(on, msr))
                    .copied()
                    .ok_or_else(|| RegisterError::new(format!("MSR {msr:#x} refused"))),
            );
        }
        values
    }

    fn read_smn(&mut self, addresses: &[u32]) -> SmnRead {
        if self.busy > 0 {
            self.busy -= 1;
            return SmnRead::Busy;
        }
        let mut values = Vec::new();
        for address in addresses {
            values.push(
                self.smn
                    .get(address)
                    .copied()
                    .ok_or_else(|| RegisterError::new(format!("SMN {address:#x} failed"))),
            );
        }
        SmnRead::Read(values)
    }
}

fn cpu(number: u8) -> LogicalCpu {
    LogicalCpu { group: 0, number }
}

/// An i9-9900K: family 6 model 0x9E, 8 cores on logical processors 0, 2, ... 14.
fn coffee_lake() -> CpuFacts {
    CpuFacts {
        vendor: CpuVendor::Intel,
        signature: CpuSignature::new(0x0009_06ed),
        brand: "Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz".to_owned(),
        cores: (0..8).map(|core| cpu(core * 2)).collect(),
    }
}

/// Every register an i9-9900K answers: `TjMax` 100, the package 57 below it, PL1 and PL2
/// limiting, the ring limited by PROCHOT, and core `n` at 60 + n below `TjMax` and 1.2 V.
fn coffee_lake_registers() -> FakeRegisters {
    let mut registers = FakeRegisters::default();
    registers.msrs.insert(key(None, 0x1a2), 0x0064_0000);
    registers.msrs.insert(key(None, 0x1b1), 0x8839_0000);
    registers.msrs.insert(key(None, 0x64f), 0x0c00_0c00);
    registers.msrs.insert(key(None, 0x6b1), 0x0001_0001);
    for core in 0..8_u8 {
        let on = Some(cpu(core * 2));
        registers.msrs.insert(key(on, 0x1a2), 0x0064_0000);
        registers
            .msrs
            .insert(key(on, 0x19c), 0x8800_0000 | (u64::from(60 - core) << 16));
        registers.msrs.insert(key(on, 0x198), 0x0000_2666_0000_2a00);
    }
    registers
}

fn ready(outcome: PlanOutcome) -> ReadPlan {
    match outcome {
        PlanOutcome::Ready(plan) => plan,
        other => panic!("expected a plan, got {other:?}"),
    }
}

fn keys(plan: &ReadPlan, lane: Lane) -> Vec<String> {
    plan.channels()
        .iter()
        .filter(|channel| channel.lane == lane)
        .map(|channel| channel.key.clone())
        .collect()
}

#[test]
fn an_intel_desktop_records_package_limits_and_cores() {
    let mut registers = coffee_lake_registers();
    let mut plan = ready(ReadPlan::probe(&coffee_lake(), &mut registers));
    assert_eq!(
        keys(&plan, Lane::Fast),
        [
            "cpu.package.temperature",
            "cpu.limit_reasons.prochot",
            "cpu.limit_reasons.thermal",
            "cpu.limit_reasons.residency_state_regulation",
            "cpu.limit_reasons.running_average_thermal_limit",
            "cpu.limit_reasons.vr_thermal_alert",
            "cpu.limit_reasons.vr_thermal_design_current",
            "cpu.limit_reasons.other",
            "cpu.limit_reasons.pl1",
            "cpu.limit_reasons.pl2",
            "cpu.limit_reasons.max_turbo_limit",
            "cpu.limit_reasons.turbo_transition_attenuation",
            "cpu.ring.limit_reasons.prochot",
            "cpu.ring.limit_reasons.thermal",
            "cpu.ring.limit_reasons.vr_thermal_alert",
            "cpu.ring.limit_reasons.amps",
            "cpu.ring.limit_reasons.pl1",
            "cpu.ring.limit_reasons.pl2",
        ],
        "the package lane"
    );
    let slow = keys(&plan, Lane::Slow);
    assert_eq!(slow.len(), 16, "a temperature and a VID per core");
    assert_eq!(
        slow[..4],
        [
            "cpu.0.temperature",
            "cpu.0.vid",
            "cpu.2.temperature",
            "cpu.2.vid"
        ],
        "named by the logical processor read on"
    );
    assert_eq!(plan.count(Lane::Fast), 18, "fast count");
    let package = &plan.channels()[0];
    assert_eq!(
        (package.unit, package.prominence),
        (Unit::Celsius, Prominence::Summary),
        "the package temperature is a summary column"
    );
    let vid = &plan.channels()[19];
    assert_eq!(vid.unit, Unit::Volts, "VID in volts");

    registers.moved_to.clear();
    let fast = plan.read(Lane::Fast, &mut registers).expect("readable");
    assert_eq!(fast[0], Some(43.0), "100 less 57");
    assert_eq!(fast[8], Some(1.0), "PL1 status bit 10");
    assert_eq!(fast[9], Some(1.0), "PL2 status bit 11");
    assert_eq!(fast[1], Some(0.0), "no PROCHOT; the log bits don't count");
    assert_eq!(fast[12], Some(1.0), "ring PROCHOT");
    assert_eq!(fast.len(), 18, "one value per fast channel");
    assert_eq!(
        registers.moved_to,
        [None],
        "the package lane reads wherever it runs, in one batch"
    );

    registers.moved_to.clear();
    let slow = plan.read(Lane::Slow, &mut registers).expect("readable");
    assert_eq!(slow.len(), 16, "one value per slow channel");
    assert_eq!(slow[0], Some(40.0), "core 0 is 60 below TjMax");
    assert_eq!(slow[14], Some(47.0), "core 7 is 53 below TjMax");
    let volts = slow[1].expect("a VID");
    assert!((volts - 1.2).abs() < 0.001, "about 1.2 V: {volts}");
    assert_eq!(
        registers.moved_to,
        (0..8).map(|core| Some(cpu(core * 2))).collect::<Vec<_>>(),
        "one batch on each core"
    );
}

#[test]
fn registers_a_processor_refuses_are_left_out() {
    let mut registers = coffee_lake_registers();
    registers.msrs.remove(&key(None, 0x64f));
    registers.msrs.remove(&key(None, 0x6b1));
    registers.msrs.insert(key(None, 0x1b1), 0x0839_0000);
    for core in 0..8_u8 {
        registers
            .msrs
            .insert(key(Some(cpu(core * 2)), 0x198), 0x0000_0000_0000_2a00);
    }
    let plan = ready(ReadPlan::probe(&coffee_lake(), &mut registers));
    assert_eq!(
        keys(&plan, Lane::Fast),
        Vec::<String>::new(),
        "no limit reasons, and an invalid package reading"
    );
    assert_eq!(
        keys(&plan, Lane::Slow)[..2],
        ["cpu.0.temperature", "cpu.2.temperature"],
        "no VID field, so temperatures alone"
    );
}

#[test]
fn limit_reasons_and_vid_need_family_6() {
    let mut facts = coffee_lake();
    facts.signature = CpuSignature::new(0x00b0_0f00);
    let mut registers = coffee_lake_registers();
    for core in 0..8_u8 {
        registers
            .msrs
            .insert(key(Some(cpu(core * 2)), 0x198), 0x0000_2666_0000_2a00);
    }
    let plan = ready(ReadPlan::probe(&facts, &mut registers));
    assert_eq!(
        keys(&plan, Lane::Fast),
        ["cpu.package.temperature"],
        "the bit names are the family 6 table's"
    );
    assert!(
        keys(&plan, Lane::Slow)
            .iter()
            .all(|key| key.ends_with("temperature")),
        "the VID field is defined for family 6"
    );
}

#[test]
fn a_core_without_its_own_tj_max_uses_the_package_one() {
    let mut registers = coffee_lake_registers();
    registers.msrs.remove(&key(Some(cpu(4)), 0x1a2));
    let mut plan = ready(ReadPlan::probe(&coffee_lake(), &mut registers));
    let slow = plan.read(Lane::Slow, &mut registers).expect("readable");
    assert_eq!(slow[4], Some(42.0), "core 2: 100 less 58");
}

#[test]
fn a_failed_register_is_a_gap_and_a_dead_lane_an_error() {
    let mut registers = coffee_lake_registers();
    let mut plan = ready(ReadPlan::probe(&coffee_lake(), &mut registers));
    registers.msrs.remove(&key(None, 0x1b1));
    let fast = plan
        .read(Lane::Fast, &mut registers)
        .expect("partly readable");
    assert_eq!(fast[0], None, "the package temperature is a gap");
    assert_eq!(fast[8], Some(1.0), "the limit reasons still read");
    registers.msrs.clear();
    assert!(
        plan.read(Lane::Fast, &mut registers).is_err(),
        "every package register failed"
    );
    assert!(
        plan.read(Lane::Slow, &mut registers).is_err(),
        "every core register failed"
    );
}

#[test]
fn an_intel_processor_with_nothing_readable_is_absent() {
    let outcome = ReadPlan::probe(&coffee_lake(), &mut FakeRegisters::default());
    assert!(
        matches!(outcome, PlanOutcome::Absent { .. }),
        "no channels: {outcome:?}"
    );
}

/// A Ryzen 9 5950X: family 19h model 21h, two CCDs.
fn vermeer(brand: &str) -> CpuFacts {
    CpuFacts {
        vendor: CpuVendor::Amd,
        signature: CpuSignature::new(0x00a2_0f10),
        brand: brand.to_owned(),
        cores: (0..16).map(|core| cpu(core * 2)).collect(),
    }
}

fn vermeer_registers() -> FakeRegisters {
    let mut registers = FakeRegisters::default();
    registers.smn.insert(0x0005_9800, 400 << 21);
    registers.smn.insert(0x0005_9954, 0x800 | 0x2f8);
    registers.smn.insert(0x0005_9958, 0x800 | 0x2e8);
    for ccd in 2..8 {
        registers.smn.insert(0x0005_9954 + ccd * 4, 0);
    }
    registers
}

#[test]
fn an_amd_desktop_records_tctl_and_each_ccd() {
    let mut registers = vermeer_registers();
    let mut plan = ready(ReadPlan::probe(
        &vermeer("AMD Ryzen 9 5950X 16-Core Processor"),
        &mut registers,
    ));
    assert_eq!(
        keys(&plan, Lane::Fast),
        ["cpu.tctl", "cpu.ccd0.temperature", "cpu.ccd1.temperature"],
        "the two CCDs that read valid"
    );
    assert_eq!(
        plan.channels()[0].prominence,
        Prominence::Summary,
        "Tctl is the summary column without a Tdie"
    );
    assert_eq!(plan.count(Lane::Slow), 0, "nothing per core");
    let values = plan.read(Lane::Fast, &mut registers).expect("readable");
    assert_eq!(
        values,
        [Some(50.0), Some(46.0), Some(44.0)],
        "400 / 8; 760 / 8 - 49"
    );
    assert_eq!(
        plan.read(Lane::Slow, &mut registers).expect("nothing"),
        [],
        "an empty slow lane"
    );
}

#[test]
fn a_busy_pci_bus_repeats_the_last_values() {
    let mut registers = vermeer_registers();
    let mut plan = ready(ReadPlan::probe(
        &vermeer("AMD Ryzen 9 5950X"),
        &mut registers,
    ));
    registers.busy = 1;
    assert_eq!(
        plan.read(Lane::Fast, &mut registers).expect("busy"),
        [None, None, None],
        "nothing read yet"
    );
    let first = plan.read(Lane::Fast, &mut registers).expect("readable");
    registers.busy = 1;
    registers.smn.insert(0x0005_9800, 480 << 21);
    assert_eq!(
        plan.read(Lane::Fast, &mut registers).expect("busy"),
        first,
        "the last read, which then ages"
    );
}

#[test]
fn the_first_ryzens_also_record_tdie() {
    let mut registers = vermeer_registers();
    let mut facts = vermeer("AMD Ryzen 7 1800X Eight-Core Processor");
    facts.signature = CpuSignature::new(0x0080_0f11);
    registers.smn.insert(0x0005_9800, (560 << 21) | (1 << 19));
    let mut plan = ready(ReadPlan::probe(&facts, &mut registers));
    assert_eq!(
        keys(&plan, Lane::Fast),
        [
            "cpu.tctl",
            "cpu.tdie",
            "cpu.ccd0.temperature",
            "cpu.ccd1.temperature"
        ],
        "Tdie after Tctl"
    );
    assert_eq!(
        plan.channels()[1].prominence,
        Prominence::Summary,
        "Tdie is the summary column"
    );
    let values = plan.read(Lane::Fast, &mut registers).expect("readable");
    assert_eq!(
        values[..2],
        [Some(21.0), Some(1.0)],
        "70 less 49 for RANGE_SEL, then 20 less for the 1800X"
    );
}

#[test]
fn a_model_k10temp_doesnt_list_records_tctl_alone() {
    let mut registers = vermeer_registers();
    let mut facts = vermeer("AMD Athlon Silver 3050U with Radeon Graphics");
    facts.signature = CpuSignature::new(0x0082_0f01);
    let plan = ready(ReadPlan::probe(&facts, &mut registers));
    assert_eq!(keys(&plan, Lane::Fast), ["cpu.tctl"], "Dali has no CCD map");
}

#[test]
fn other_processors_are_absent_and_a_held_bus_fails() {
    let mut facts = vermeer("AMD FX-8350");
    facts.signature = CpuSignature::new(0x0060_0f20);
    assert!(
        matches!(
            ReadPlan::probe(&facts, &mut vermeer_registers()),
            PlanOutcome::Absent { .. }
        ),
        "family 15h"
    );
    let mut facts = coffee_lake();
    facts.vendor = CpuVendor::Other(0);
    assert!(
        matches!(
            ReadPlan::probe(&facts, &mut FakeRegisters::default()),
            PlanOutcome::Absent { .. }
        ),
        "another vendor"
    );
    let mut registers = vermeer_registers();
    registers.busy = usize::MAX;
    assert!(
        matches!(
            ReadPlan::probe(&vermeer("AMD Ryzen 9 5950X"), &mut registers),
            PlanOutcome::Failed { .. }
        ),
        "the PCI bus mutex never came free"
    );
    let mut registers = vermeer_registers();
    registers.smn.remove(&0x0005_9800);
    assert!(
        matches!(
            ReadPlan::probe(&vermeer("AMD Ryzen 9 5950X"), &mut registers),
            PlanOutcome::Failed { .. }
        ),
        "no Tctl"
    );
}

/// A worker's output split into its handshake and the answers after it.
#[derive(Debug)]
struct Served<'output> {
    handshake: Handshake,
    answers: Vec<&'output str>,
}

fn handshake_of(output: &str) -> Served<'_> {
    let mut reader = HandshakeReader::default();
    let mut lines = output.lines();
    for line in lines.by_ref() {
        if let Some(handshake) = reader.accept(line).expect("a handshake line") {
            return Served {
                handshake,
                answers: lines.collect(),
            };
        }
    }
    panic!("no handshake in {output:?}");
}

#[test]
fn the_worker_lists_its_channels_then_answers_each_request() {
    let mut registers = coffee_lake_registers();
    let outcome = ReadPlan::probe(&coffee_lake(), &mut registers);
    let mut output = Vec::new();
    pawnio::worker_loop(
        WorkerStart::from_outcome(outcome, "PawnIO 2.1.0".to_owned(), registers),
        &b"read fast\nread slow\n"[..],
        &mut output,
    )
    .expect("served");
    let output = String::from_utf8(output).expect("text");
    let Served { handshake, answers } = handshake_of(&output);
    let Handshake::Ready { channels, detail } = handshake else {
        panic!("expected ready, got {handshake:?}");
    };
    assert_eq!(channels.len(), 34, "18 fast and 16 slow");
    assert_eq!(detail, "PawnIO 2.1.0", "the detail");
    assert_eq!(answers.len(), 2, "one answer per request");
    let WorkerLine::Values { lane, values } = WorkerLine::parse(answers[0]).expect("values") else {
        panic!("expected values: {}", answers[0]);
    };
    assert_eq!(
        (lane, values.len(), values[0]),
        (Lane::Fast, 18, Some(43.0)),
        "fast"
    );
    let WorkerLine::Values { lane, values } = WorkerLine::parse(answers[1]).expect("values") else {
        panic!("expected values: {}", answers[1]);
    };
    assert_eq!(
        (lane, values.len(), values[0]),
        (Lane::Slow, 16, Some(40.0)),
        "slow"
    );
}

#[test]
fn the_worker_reports_a_dead_lane_and_stops_on_a_bad_request() {
    let mut registers = coffee_lake_registers();
    let outcome = ReadPlan::probe(&coffee_lake(), &mut registers);
    registers.msrs.clear();
    let mut output = Vec::new();
    let result = pawnio::worker_loop(
        WorkerStart::from_outcome(outcome, String::new(), registers),
        &b"read fast\nwrite fast\nread slow\n"[..],
        &mut output,
    );
    assert!(result.is_err(), "a request it doesn't know ends the worker");
    let output = String::from_utf8(output).expect("text");
    let answers = handshake_of(&output).answers;
    assert_eq!(answers.len(), 1, "nothing after the bad request");
    assert!(
        matches!(
            WorkerLine::parse(answers[0]),
            Ok(WorkerLine::Error {
                lane: Lane::Fast,
                ..
            })
        ),
        "every register failed: {}",
        answers[0]
    );
}

#[test]
fn an_absent_worker_says_why_and_stops() {
    let outcome = PlanOutcome::Absent {
        reason: "not an Intel or AMD Zen processor".to_owned(),
    };
    let mut output = Vec::new();
    pawnio::worker_loop(
        WorkerStart::from_outcome(outcome, String::new(), FakeRegisters::default()),
        &b"read fast\n"[..],
        &mut output,
    )
    .expect("served");
    assert_eq!(
        String::from_utf8(output).expect("text"),
        "blackbox-pawnio 1\nabsent not an Intel or AMD Zen processor\n",
        "the header and the reason, no answers"
    );
}

#[test]
fn a_handshake_follows_the_protocol() {
    let mut reader = HandshakeReader::default();
    assert!(
        reader
            .accept("channel fast celsius summary cpu.tctl")
            .is_err(),
        "the header comes first"
    );
    let mut reader = HandshakeReader::default();
    assert_eq!(reader.accept("blackbox-pawnio 1"), Ok(None), "the header");
    assert_eq!(
        reader.accept("channel fast celsius summary cpu.tctl"),
        Ok(None),
        "a channel"
    );
    assert!(
        reader
            .accept("channel fast celsius detail cpu.tctl")
            .is_err(),
        "a channel listed twice"
    );
    let mut reader = HandshakeReader::default();
    assert_eq!(reader.accept("blackbox-pawnio 1"), Ok(None), "the header");
    assert!(
        reader.accept("values fast 1").is_err(),
        "values before ready"
    );
    let mut reader = HandshakeReader::default();
    assert_eq!(reader.accept("blackbox-pawnio 1"), Ok(None), "the header");
    assert_eq!(
        reader.accept("failed loading IntelMSR failed"),
        Ok(Some(Handshake::Failed {
            reason: "loading IntelMSR failed".to_owned()
        })),
        "a failure ends it"
    );
}
