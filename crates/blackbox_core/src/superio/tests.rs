use super::{Chip, Family, Sensors};
use crate::channel::Prominence;
use crate::pawnio::Lane;
use crate::unit::Unit;

/// Synthetic register values exercise the production decoder without a live I/O port.
fn ite(register: u16) -> Option<u8> {
    match register {
        0x00 => Some(0x11),
        0x06 => Some(0x04),
        0x0c => Some(0x30),
        0x13 => Some(0x70),
        0x50 => Some(0x7f),
        0x51 => Some(0x38),
        0x77 => Some(0x2a),
        0x20 => Some(100),
        0x21 => Some(167),
        0x22 | 0x23 => Some(166),
        0x24..=0x26 => Some(90),
        0x29..=0x2e => Some(47),
        0x0d => Some(0xa3),
        0x18 => Some(0x02),
        0x80 => Some(0xc2),
        0x81 => Some(0x01),
        _ => None,
    }
}

fn nuvoton(register: u16) -> Option<u8> {
    match register {
        0x40 => Some(1),
        0x5d => Some(0),
        0x480 => Some(150),
        0x481 => Some(125),
        0x483 => Some(206),
        0x484 => Some(126),
        0x488 => Some(190),
        0x490 => Some(33),
        0x491 => Some(40),
        0x492 => Some(73),
        0x493 => Some(65),
        0x4c2 => Some(0x05),
        0x4c3 => Some(0xdc),
        0x4ce => Some(0x03),
        0x4cf => Some(0xe8),
        _ => None,
    }
}

fn probe(id: u16, manufacturer: &str, product: &str) -> Sensors {
    let chip = Chip::identify(id).unwrap();
    match chip.family() {
        Family::Ite => Sensors::probe(chip, 0, manufacturer, product, ite),
        Family::Nuvoton => Sensors::probe(chip, 0, manufacturer, product, nuvoton),
    }
    .unwrap()
}

fn value(sensors: &Sensors, values: &[Option<f64>], key: &str) -> Option<f64> {
    assert_eq!(values.len(), sensors.channels().len());
    let index = sensors
        .channels()
        .iter()
        .position(|channel| channel.key == key)
        .unwrap_or_else(|| panic!("missing channel {key}"));
    values[index]
}

fn close(value: Option<f64>, expected: f64) {
    assert!(
        value.is_some_and(|v| (v - expected).abs() < 1e-8),
        "{value:?} expected {expected}"
    );
}

#[test]
fn identification_respects_ite_model_bytes_and_nuvoton_revision_bits() {
    let primary = Chip::identify(0x8688).unwrap();
    assert_eq!(primary.family(), Family::Ite);
    assert_eq!(primary.name(), "IT8688E");
    assert_eq!(Chip::identify(0x8733).unwrap().name(), "IT8792E");
    for id in [0xd428, 0xd42b, 0xd42f] {
        let chip = Chip::identify(id).unwrap();
        assert_eq!(chip.family(), Family::Nuvoton);
        assert_eq!(chip.name(), "NCT6798D");
    }
    assert_eq!(Chip::identify(0xd423).unwrap().name(), "NCT6796D");
    for unknown in [0, 0xffff, 0x868a, 0x8883, 0xd430, 0xd592] {
        assert_eq!(Chip::identify(unknown), None, "ID {unknown:x}");
    }
}

#[test]
fn stopped_reset_unreadable_and_wrong_bank_monitors_are_not_probed() {
    for id in [0x8688, 0x8733, 0xc333, 0xd42b] {
        let chip = Chip::identify(id).unwrap();
        for config in [None, Some(0), Some(0x80), Some(0xff)] {
            assert!(Sensors::probe(chip, 0, "", "", |_| config).is_none());
        }
    }
    for bank in [None, Some(0x20), Some(0x40), Some(0x80)] {
        let chip = Chip::identify(0x8688).unwrap();
        assert!(
            Sensors::probe(chip, 0, "", "", |register| match register {
                0x00 => Some(0x11),
                0x06 => bank,
                _ => panic!("unexpected register {register:x} in an unknown bank"),
            })
            .is_none()
        );
    }
}

#[test]
fn z390_uses_the_primary_controllers_dividers_and_mos_input() {
    let mut sensors = probe(
        0x8688,
        "Gigabyte Technology Co., Ltd.",
        "Z390 AORUS PRO WIFI-CF",
    );
    let readings = sensors.read(ite);
    close(value(&sensors, &readings, "board.0.vcore"), 1.2);
    close(value(&sensors, &readings, "board.0.rail.3v3"), 3.304_596);
    close(value(&sensors, &readings, "board.0.rail.12v"), 11.952);
    close(value(&sensors, &readings, "board.0.rail.5v"), 4.98);
    close(value(&sensors, &readings, "board.0.dram"), 1.08);
    close(value(&sensors, &readings, "board.0.vrm.temperature"), 47.0);
    close(value(&sensors, &readings, "board.0.fan.cpu"), 1000.0);
    close(value(&sensors, &readings, "board.0.fan.system.3"), 1500.0);
    let mut summary = Vec::new();
    for channel in sensors.channels() {
        assert_eq!(channel.lane, Lane::Slow);
        if channel.prominence == Prominence::Summary {
            summary.push((channel.key.as_str(), channel.unit));
        }
    }
    assert_eq!(
        summary,
        [
            ("board.0.vcore", Unit::Volts),
            ("board.0.vrm.temperature", Unit::Celsius),
            ("board.0.fan.cpu", Unit::Rpm)
        ]
    );
}

/// The monitor bytes and displayed readings come from the public Z390 M Gaming
/// report attached to `LibreHardwareMonitor` issue 301, file 5248950. No other
/// hardware or system information from the report is needed.
#[test]
fn z390_monitor_matches_the_report_including_digital_cpu_temperature() {
    let chip = Chip::identify(0x8688).unwrap();
    let registers = |register| match register {
        0x00 => Some(0x19),
        0x06 => Some(0),
        0x0c => Some(0x10),
        0x0d => Some(0x85),
        0x13 => Some(0x77),
        0x18 => Some(0x03),
        0x20 => Some(0x76),
        0x21 | 0x22 => Some(0xab),
        0x23 => Some(0xaa),
        0x2b => Some(0x1d),
        0x2d => Some(0x28),
        0x50 => Some(0xff),
        0x51 => Some(0x18),
        0x77 => Some(0x2e),
        _ => None,
    };
    let mut sensors = Sensors::probe(chip, 0, "Gigabyte", "Z390 M GAMING-CF", registers).unwrap();
    let readings = sensors.read(registers);
    close(value(&sensors, &readings, "board.0.vcore"), 1.416);
    close(value(&sensors, &readings, "board.0.rail.3v3"), 3.383_748);
    close(value(&sensors, &readings, "board.0.rail.12v"), 12.312);
    close(value(&sensors, &readings, "board.0.rail.5v"), 5.1);
    close(value(&sensors, &readings, "board.0.cpu.temperature"), 29.0);
    close(value(&sensors, &readings, "board.0.vrm.temperature"), 40.0);
    close(
        value(&sensors, &readings, "board.0.fan.cpu"),
        749.167_591_56,
    );
}

#[test]
fn multiplexed_voltage_pins_do_not_report_a_vrm_temperature() {
    let mut sensors = probe(0x8688, "Gigabyte", "Z390 AORUS PRO");
    let readings = sensors.read(|register| match register {
        0x77 => Some(0x26),
        0x2d => panic!("temperature five is a voltage input"),
        _ => ite(register),
    });
    assert_eq!(value(&sensors, &readings, "board.0.vrm.temperature"), None);
    close(
        value(&sensors, &readings, "board.0.pcie.x16.temperature"),
        47.0,
    );
    let reprobe = Sensors::probe(
        Chip::identify(0x8688).unwrap(),
        0,
        "Gigabyte",
        "Z390 AORUS PRO",
        |register| match register {
            0x77 => Some(4),
            _ => ite(register),
        },
    )
    .unwrap();
    assert!(
        reprobe
            .channels()
            .iter()
            .all(|channel| channel.key != "board.0.vrm.temperature")
    );
}

#[test]
fn a_second_controller_gets_independent_pin_scaling_and_header_numbers() {
    let chip = Chip::identify(0x8733).unwrap();
    let mut sensors = Sensors::probe(chip, 1, "Gigabyte", "Z390 AORUS PRO WIFI-CF", ite).unwrap();
    let readings = sensors.read(|register| {
        assert!(register < 0x100);
        assert!(!matches!(register, 0x06 | 0x77 | 0x80..=0x83));
        ite(register)
    });
    close(value(&sensors, &readings, "board.1.voltage.0"), 1.1);
    close(value(&sensors, &readings, "board.1.fan.1"), 1000.0);
    assert!(
        sensors
            .channels()
            .iter()
            .all(|channel| channel.prominence == Prominence::Detail)
    );
}

#[test]
fn an_unrecognized_identity_never_inherits_wiring_from_a_near_match() {
    for (id, vendor, model) in [
        (0x8688, "Gigabyte", "Z390 AORUS PRO WIFI REV 2"),
        (0x8688, "ASUS", "Z390 AORUS PRO WIFI"),
        (0x8689, "Gigabyte", "Z390 AORUS PRO WIFI"),
        (0x8688, "", ""),
    ] {
        let mut sensors = probe(id, vendor, model);
        let readings = sensors.read(ite);
        close(value(&sensors, &readings, "board.0.voltage.2"), 1.992);
        close(value(&sensors, &readings, "board.0.temperature.5"), 47.0);
        close(value(&sensors, &readings, "board.0.fan.1"), 1000.0);
        assert!(
            sensors
                .channels()
                .iter()
                .all(|channel| channel.prominence == Prominence::Detail)
        );
    }
}

#[test]
fn tachometer_modes_and_alternate_sixth_counter_are_checked() {
    let sensors = probe(0x8721, "", "");
    assert!(
        sensors
            .channels()
            .iter()
            .all(|channel| channel.key != "board.0.fan.1")
    );
    let chip = Chip::identify(0x8665).unwrap();
    let read = |register| match register {
        0x0b => Some(8),
        0x93 => Some(0xa3),
        0x94 => Some(2),
        0x4c | 0x4d => panic!("sixth fan uses the alternate register pair"),
        _ => ite(register),
    };
    let mut sensors = Sensors::probe(chip, 0, "", "", read).unwrap();
    let values = sensors.read(read);
    close(value(&sensors, &values, "board.0.voltage.0"), 1.09);
    close(value(&sensors, &values, "board.0.fan.6"), 1000.0);
}

#[test]
fn conflicting_adc_calibrations_do_not_hide_the_temperature_or_fan() {
    let mut sensors = probe(0x8790, "", "");
    let values = sensors.read(ite);
    close(value(&sensors, &values, "board.0.temperature.1"), 47.0);
    close(value(&sensors, &values, "board.0.fan.1"), 1000.0);
    assert!(
        sensors
            .channels()
            .iter()
            .all(|channel| channel.unit != Unit::Volts)
    );
}

#[test]
fn no_pulses_is_distinct_from_a_missing_or_invalid_counter() {
    let mut sensors = probe(0x8688, "", "");
    let stopped = |register| match register {
        0x0d | 0x18 => Some(0xff),
        _ => ite(register),
    };
    let fan = "board.0.fan.1";
    let initial = sensors.read(stopped);
    assert_eq!(value(&sensors, &initial, fan), None);
    let running = sensors.read(ite);
    close(value(&sensors, &running, fan), 1000.0);
    let halted = sensors.read(stopped);
    close(value(&sensors, &halted, fan), 0.0);
    for high in [None, Some(0)] {
        let values = sensors.read(|register| match register {
            0x0d => Some(0),
            0x18 => high,
            _ => ite(register),
        });
        assert_eq!(value(&sensors, &values, fan), None);
    }
}

#[test]
fn a_bad_read_or_changed_mode_never_moves_subsequent_values() {
    let chip = Chip::identify(0x8688).unwrap();
    let mut sensors = probe(0x8688, "", "");
    let bad = |register| match register {
        0x20 | 0x29 => Some(0),
        0x21 | 0x2a => Some(0xff),
        0x18 | 0x22 => None,
        0x2b => Some(0x7f),
        0x2c => Some(0x80),
        _ => ite(register),
    };
    let restart = Sensors::probe(chip, 0, "", "", bad).unwrap();
    assert_eq!(restart.channels(), sensors.channels());
    let values = sensors.read(bad);
    for key in [
        "voltage.0",
        "voltage.1",
        "voltage.2",
        "temperature.1",
        "temperature.2",
        "temperature.3",
        "temperature.4",
        "fan.1",
    ] {
        assert_eq!(value(&sensors, &values, &format!("board.0.{key}")), None);
    }
    close(value(&sensors, &values, "board.0.fan.4"), 1500.0);
    let disabled = sensors.read(|register| match register {
        0x50 | 0x13 | 0x0c => Some(0),
        0x20..=0x27 | 0x0d..=0x0f => panic!("disabled input read"),
        _ => ite(register),
    });
    assert_eq!(value(&sensors, &disabled, "board.0.voltage.0"), None);
    close(value(&sensors, &disabled, "board.0.temperature.1"), 47.0);
    assert_eq!(sensors.read(|_| None), vec![None; sensors.channels().len()]);
}

#[test]
fn the_same_nuvoton_adc_can_measure_different_rails() {
    let mut asus = probe(
        0xd42b,
        "ASUSTeK COMPUTER INC.",
        "ROG STRIX B760-I GAMING WIFI",
    );
    let readings = asus.read(nuvoton);
    close(value(&asus, &readings, "board.0.rail.5v"), 5.0);
    close(value(&asus, &readings, "board.0.rail.12v"), 12.096);
    close(value(&asus, &readings, "board.0.vrm.temperature"), 73.0);
    close(value(&asus, &readings, "board.0.fan.cpu"), 1500.0);

    let mut asrock = probe(0xd802, "ASRock", "B650M-C");
    let readings = asrock.read(|register| match register {
        0x481 => Some(228),
        0x484 => Some(208),
        _ => nuvoton(register),
    });
    close(value(&asrock, &readings, "board.0.rail.12v"), 12.0384);
    close(value(&asrock, &readings, "board.0.rail.5v"), 4.992);
    close(value(&asrock, &readings, "board.0.fan.chassis.3"), 1000.0);
    assert!(
        asrock
            .channels()
            .iter()
            .all(|channel| channel.key != "board.0.vrm.temperature")
    );
}

#[test]
fn a_vrm_label_uses_the_boards_fixed_input_not_the_fan_control_source() {
    let mut msi = probe(
        0xd451,
        "Micro-Star International Co., Ltd.",
        "MEG X570 ACE (MS-7C35)",
    );
    let readings = msi.read(nuvoton);
    close(value(&msi, &readings, "board.0.vrm.temperature"), 73.0);
    let mut asrock = probe(0xc562, "asrock", " B450M Pro4 ");
    let readings = asrock.read(nuvoton);
    close(value(&asrock, &readings, "board.0.vrm.temperature"), 65.0);
    let mut tuf = probe(0xd42b, "ASUS", "TUF GAMING X570-PLUS (WI-FI)");
    let readings = tuf.read(nuvoton);
    close(value(&tuf, &readings, "board.0.temperature.3"), 73.0);
    close(value(&tuf, &readings, "board.0.fan.cpu.optional"), 1000.0);
    assert!(
        tuf.channels()
            .iter()
            .all(|channel| channel.key != "board.0.vrm.temperature")
    );
}

#[test]
fn nuvoton_unknown_boards_report_direct_temperatures_adc_steps_and_rpm() {
    let mut sensors = probe(0xd428, "", "");
    let readings = sensors.read(|register| {
        assert_ne!(register, 0x488, "VBAT monitor is disabled");
        nuvoton(register)
    });
    close(value(&sensors, &readings, "board.0.voltage.1"), 1.0);
    close(value(&sensors, &readings, "board.0.temperature.1"), 33.0);
    close(value(&sensors, &readings, "board.0.fan.2"), 1500.0);
    close(value(&sensors, &readings, "board.0.fan.7"), 1000.0);
    for (counter, expected) in [
        (None, None),
        (Some(0xff), None),
        (Some(0xfe), None),
        (Some(0), Some(0.0)),
    ] {
        let readings = sensors.read(|register| match register {
            0x4c2 | 0x4c3 => counter,
            _ => nuvoton(register),
        });
        assert_eq!(value(&sensors, &readings, "board.0.fan.2"), expected);
    }
    let battery = |register| match register {
        0x5d => Some(1),
        _ => nuvoton(register),
    };
    let mut sensors = Sensors::probe(Chip::identify(0xd428).unwrap(), 1, "", "", battery).unwrap();
    let enabled = sensors.read(battery);
    close(value(&sensors, &enabled, "board.1.voltage.8"), 1.52);
    let disabled = sensors.read(nuvoton);
    assert_eq!(value(&sensors, &disabled, "board.1.voltage.8"), None);
}

#[test]
fn legacy_nuvoton_temperature_selectors_and_counter_encodings() {
    let read = |register| match register {
        0x40 | 0x152 | 0x506 | 0x621 => Some(1),
        0x18 => Some(0),
        0x622 | 0x630 => Some(2),
        0x27 => Some(41),
        0x150 => panic!("temperature two disabled"),
        0x631 => Some(0xa3),
        0x632 => Some(42),
        0x633 => Some(6),
        0x550 => Some(203),
        _ => None,
    };
    let mut older = Sensors::probe(Chip::identify(0xb473).unwrap(), 0, "", "", read).unwrap();
    let values = older.read(read);
    close(value(&older, &values, "board.0.voltage.7"), 1.624);
    close(value(&older, &values, "board.0.temperature.1"), 41.0);
    close(value(&older, &values, "board.0.fan.1"), 1000.0);
    for byte in [Some(0), Some(0xff), None] {
        let stopped = older.read(|reg| match reg {
            0x630 | 0x631 => byte,
            _ => read(reg),
        });
        assert_eq!(value(&older, &stopped, "board.0.fan.1"), byte.map(|_| 0.0));
    }

    let mut newer = Sensors::probe(Chip::identify(0xc333).unwrap(), 0, "", "", read).unwrap();
    let values = newer.read(read);
    close(value(&newer, &values, "board.0.fan.2"), 1000.0);
    for byte in [Some(0), Some(0xff), None] {
        let stopped = newer.read(|reg| match reg {
            0x632 | 0x633 => byte,
            _ => read(reg),
        });
        assert_eq!(value(&newer, &stopped, "board.0.fan.2"), byte.map(|_| 0.0));
    }
    assert!(
        newer
            .channels()
            .iter()
            .all(|channel| channel.key != "board.0.temperature.2")
    );
}

#[test]
fn unknown_dividers_remain_numbered_even_on_a_recognized_board() {
    let mut strix = probe(0xd802, "ASUS", "ROG STRIX X670E-E GAMING WIFI");
    let values = strix.read(nuvoton);
    close(value(&strix, &values, "board.0.voltage.0"), 1.2);
    close(value(&strix, &values, "board.0.rail.5v"), 5.0);
    close(value(&strix, &values, "board.0.vrm.temperature"), 40.0);
    assert!(
        strix
            .channels()
            .iter()
            .all(|channel| channel.key != "board.0.vcore")
    );
}

#[test]
fn a_ddr5_supply_and_sixth_header_use_the_b650_placements() {
    let chip = Chip::identify(0x8689).unwrap();
    let read = |register| match register {
        0x0c => Some(0x34),
        0x26 => Some(165),
        0x4c => Some(0xa3),
        0x4d => Some(2),
        _ => ite(register),
    };
    let mut sensors = Sensors::probe(chip, 0, "Gigabyte", "B650 AORUS ELITE AX", read).unwrap();
    let values = sensors.read(read);
    close(value(&sensors, &values, "board.0.ddr5.5v"), 4.95);
    close(value(&sensors, &values, "board.0.fan.cpu.optional"), 1000.0);
}
